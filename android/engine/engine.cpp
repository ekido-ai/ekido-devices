// The model engine for `xyz.ekido.app.Engine`: loads one model and answers a piece's rows side by side.
// Always takes the likeliest next word, like our own checkers, so two phones can be compared.

#include <android/log.h>
#include <jni.h>
#include <sched.h>

#include <algorithm>
#include <atomic>
#include <cstdio>
#include <cstdlib>
#include <map>
#include <string>
#include <thread>
#include <utility>
#include <vector>

#include "ggml-cpu.h"
#include "fast.h"
#include "llama.h"
#include "npu.h"
#include "scorer.h"
#include "tune.h"

namespace {

std::atomic<bool> stop_now{false};

// Times only, never what a row says: in the phone's log for the app, and on screen for the test tool.
template <typename... T>
void report(const char* format, T... values) {
    __android_log_print(ANDROID_LOG_INFO, "ekido-engine", format, values...);
    if (std::getenv("EKIDO_TIMES")) { std::fprintf(stderr, format, values...); std::fputc('\n', stderr); }
}
constexpr int kThreads = tune::kDefault.threads;
int groups = 2;  // of rows, with the NPU: one is on the CPU while another is on the NPU

bool stay_on(int core) {
    cpu_set_t set;
    CPU_ZERO(&set);
    CPU_SET(core, &set);
    return sched_setaffinity(0, sizeof(set), &set) == 0;
}

// Gives this thread and each helper a fast core of its own. Android otherwise wakes a helper on the core of the thread that woke it,
// and the two then wait for each other: one step took 5 ms instead of a fraction of one. If Android doesn't allow it, nothing changes.
void use_fast_cores(ggml_threadpool_params& params, std::vector<int>& core_of, std::vector<int> chosen) {
    const int count = static_cast<int>(core_of.size());
    if (static_cast<int>(chosen.size()) < count) return;
    chosen.resize(count);
    // The library hands the cores to the helpers in order and leaves the last one to the thread that calls it.
    std::sort(chosen.begin(), chosen.end());
    if (!stay_on(chosen.back())) return;
    for (int i = 0; i < count; i++) {
        core_of[i] = chosen[(i + count - 1) % count];
        params.cpumask[chosen[i]] = true;
    }
    params.strict_cpu = true;
}

// Android forgets which cores the threads chose whenever the app comes to the front or leaves it. So every thread of a group takes its
// core again from time to time; it costs a small fraction of a millisecond.
void take_cores(ggml_threadpool* threads, const std::vector<int>& core_of) {
    if (core_of[0] < 0) return;
    alignas(16) char memory[16384];
    ggml_context* ctx = ggml_init({sizeof(memory), memory, false});
    if (ctx == nullptr) return;
    ggml_tensor* one = ggml_new_tensor_1d(ctx, GGML_TYPE_F32, 1);
    ggml_set_f32(one, 0);
    ggml_cgraph* graph = ggml_new_graph_custom(ctx, 4, false);
    auto pin = [](ggml_tensor*, const ggml_tensor*, int thread, int, void* cores) {
        stay_on(static_cast<const int*>(cores)[thread]);
    };
    ggml_build_forward_expand(graph, ggml_map_custom1(ctx, one, pin, GGML_N_TASKS_MAX, const_cast<int*>(core_of.data())));
    ggml_cplan plan = ggml_graph_plan(graph, static_cast<int>(core_of.size()), threads);
    std::vector<uint8_t> work(plan.work_size);
    plan.work_data = work.data();
    ggml_graph_compute(graph, &plan);
    ggml_free(ctx);
}

// The model and its helper threads. Without threads of its own, llama.cpp starts new ones for every word, which was up to 2.5 times slower on a phone.
struct Loaded {
    llama_model* model = nullptr;
    ggml_threadpool* threads = nullptr;
    std::unique_ptr<Scorer> scorer;  // null: score every word
    std::unique_ptr<Npu> npu;        // null: the CPU does everything
    std::unique_ptr<Fast> fast;      // does all the work, and `model` only knows the words
    tune::Setting setting = tune::kDefault;
    std::vector<int> core_of;
    tune::Clock::time_point deadline = tune::Clock::time_point::max();

    bool stopped() const {
        return stop_now || (deadline != tune::Clock::time_point::max() && tune::Clock::now() >= deadline);
    }
};

void add(llama_batch& batch, llama_token token, int pos, int first, int count, bool logits) {
    const int i = batch.n_tokens++;
    batch.token[i] = token;
    batch.pos[i] = pos;
    batch.n_seq_id[i] = count;
    for (int k = 0; k < count; k++) batch.seq_id[i][k] = first + k;
    batch.logits[i] = logits;
}

// For answers.cpp: where the time goes, by kind of step. Null in the app.
std::map<std::string, double>* step_times = nullptr;

bool time_step(ggml_tensor* step, bool before, void*) {
    static int64_t start = 0;
    if (before) {
        start = ggml_time_us();
        return true;
    }
    std::string name = step->name;
    name = name.substr(0, name.find_first_of("-0123456789 "));
    (*step_times)[std::string(ggml_op_name(step->op)) + " " + name] += (ggml_time_us() - start) / 1e6;
    return true;
}

bool answer(const Loaded& loaded, Row* rows, int count, int max_tokens) {
    const llama_vocab* vocab = llama_model_get_vocab(loaded.model);
    const int words = llama_vocab_n_tokens(vocab);
    // The rows of a run start with the same instruction. It is read once, for all of them; each row keeps at least one word of its own.
    int same = static_cast<int>(rows[0].prompt.size()) - 1, total = 0;
    for (int i = 0; i < count; i++) {
        const auto& prompt = rows[i].prompt;
        same = std::min(same, static_cast<int>(prompt.size()) - 1);
        same = static_cast<int>(std::mismatch(prompt.begin(), prompt.begin() + same, rows[0].prompt.begin()).first - prompt.begin());
        total += static_cast<int>(prompt.size());
    }
    total -= same * (count - 1);

    llama_context_params params = llama_context_default_params();
    params.n_ctx = (total + max_tokens * count + 255) / 256 * 256;
    params.n_seq_max = count;
    params.kv_unified = true;
    params.n_batch = std::max(total, count);
    params.n_ubatch = std::min(256, static_cast<int>(params.n_batch));
    params.n_outputs_max = count;  // otherwise it keeps room for a score of every word in the vocabulary, for every word it reads
    params.n_threads = params.n_threads_batch = loaded.setting.threads;
    params.abort_callback = [](void* data) { return static_cast<const Loaded*>(data)->stopped(); };
    params.abort_callback_data = const_cast<Loaded*>(&loaded);
    // After the first word the model hands over what it ended with, and Scorer picks the word.
    params.pooling_type = LLAMA_POOLING_TYPE_LAST;
    if (step_times != nullptr) params.cb_eval = time_step;
    llama_context* context = llama_init_from_model(loaded.model, params);
    if (context == nullptr) return false;
    llama_attach_threadpool(context, loaded.threads, loaded.threads);
    llama_batch batch = llama_batch_init(static_cast<int>(params.n_batch), 0, count);

    for (int at = 0; at < same; at++) add(batch, rows[0].prompt[at], at, 0, count, false);
    for (int i = 0; i < count; i++) {
        const int size = static_cast<int>(rows[i].prompt.size());
        for (int at = same; at < size; at++) add(batch, rows[i].prompt[at], at, i, 1, at == size - 1);
        rows[i].logits = batch.n_tokens - 1;
    }
    Scorer* scorer = loaded.scorer.get();
    if (scorer != nullptr) {
        std::vector<llama_token> used;
        for (int i = 0; i < count; i++) used.insert(used.end(), rows[i].prompt.begin(), rows[i].prompt.end());
        if (!scorer->prepare(std::move(used))) scorer = nullptr;
    }
    bool ok = true, first = true;
    const auto start = ggml_time_us();
    int64_t read = 0, scoring = 0;
    std::vector<float> states;
    std::vector<llama_token> picked;
    for (int step = 0; batch.n_tokens > 0; step++) {
        if (step % 16 == 0) take_cores(loaded.threads, loaded.core_of);
        if (loaded.stopped() || llama_decode(context, batch) != 0) {
            ok = false;
            break;
        }
        batch.n_tokens = 0;
        const bool short_list = scorer != nullptr && !first;
        if (short_list) {
            states.clear();
            for (int i = 0; i < count; i++) {
                if (rows[i].done) continue;
                const float* state = llama_get_embeddings_seq(context, i);
                states.insert(states.end(), state, state + scorer->size());
            }
            const auto before = ggml_time_us();
            if (!scorer->best(states, static_cast<int>(states.size()) / scorer->size(), picked)) {
                ok = false;
                break;
            }
            scoring += ggml_time_us() - before;
        }
        int at = 0;
        for (int i = 0; i < count; i++) {
            Row& row = rows[i];
            if (row.done) continue;
            llama_token next;
            if (short_list) {
                next = picked[at++];
            } else {
                const float* logits = llama_get_logits_ith(context, row.logits);
                next = static_cast<llama_token>(std::max_element(logits, logits + words) - logits);
            }
            if (llama_vocab_is_eog(vocab, next)) {
                row.done = true;
                continue;
            }
            char piece[256];
            const int length = llama_token_to_piece(vocab, next, piece, sizeof(piece), 0, false);
            if (length > 0) row.text.append(piece, length);
            row.tokens++;
            if (row.tokens >= max_tokens) {
                row.done = true;
                continue;
            }
            row.logits = batch.n_tokens;
            add(batch, next, static_cast<int>(row.prompt.size()) + row.tokens - 1, i, 1, true);
        }
        if (first && scorer != nullptr) llama_set_embeddings(context, true);
        if (first) read = ggml_time_us() - start;
        first = false;
    }
    report("[%d rows, %d words, first %d shared: reading %.2f s, writing %.2f s, of it scoring %.2f s]", count, total, same, read / 1e6, (ggml_time_us() - start - read) / 1e6, scoring / 1e6);
    llama_batch_free(batch);
    llama_free(context);
    return ok;
}

bool answer_fast(const Loaded& loaded, std::vector<Row>& rows, int max_tokens) {
    if (rows.empty()) return true;
    const auto start = ggml_time_us();
    const bool ok = loaded.fast->answer(rows, max_tokens, stop_now, groups, loaded.deadline);
    const double seconds = (ggml_time_us() - start) / 1e6;
    int tokens = 0;
    for (const Row& row : rows) tokens += row.tokens;
    const double percent = 100.0 / loaded.setting.threads;
    report("[%d rows, %d steps: %.1f s, %.0f tokens/s; NPU %.1f s; cores: %.0f%% waiting, %.0f%% choosing words]", int(rows.size()), loaded.fast->steps, seconds, tokens / seconds,
           loaded.fast->npu_seconds, percent * loaded.fast->wait_seconds / seconds, percent * loaded.fast->score_seconds / seconds);
    return ok;
}

// False when stopped, or when a row doesn't fit.
bool run_rows(const Loaded& loaded, const std::vector<std::string>& prompts, int max_tokens, std::vector<Row>& rows) {
    const llama_vocab* vocab = llama_model_get_vocab(loaded.model);
    const int count = static_cast<int>(prompts.size());
    rows.assign(count, Row{});
    for (int i = 0; i < count; i++) {
        const auto length = static_cast<int>(prompts[i].size());
        rows[i].prompt.resize(length + 8);
        // Control words written inside a row stay plain text.
        const int size = llama_tokenize(vocab, prompts[i].data(), length, rows[i].prompt.data(), length + 8, true, false);
        if (size <= 0) return false;
        rows[i].prompt.resize(size);
    }
    if (loaded.fast) return answer_fast(loaded, rows, max_tokens);
    for (int from = 0; from < count;) {
        if (loaded.stopped()) return false;
        int n = 0, words = 0;
        while (n < loaded.setting.rows && from + n < count) {
            words += static_cast<int>(rows[from + n].prompt.size()) + max_tokens;
            if (words > kMaxContext) break;
            n++;
        }
        if (n == 0 || !answer(loaded, &rows[from], n, max_tokens)) return false;
        from += n;
    }
    return true;
}

bool configure(Loaded& loaded, const char* path, const std::vector<tune::Core>& cores, tune::Setting setting) {
    if (loaded.fast) {
        std::vector<int> chosen(setting.threads, -1);
        if (cores.size() >= chosen.size()) {
            for (int i = 0; i < setting.threads; i++) chosen[i] = cores[i].id;
        }
        if (!loaded.fast->configure(chosen, setting.rows)) return false;
    } else if (!loaded.threads || loaded.setting.threads != setting.threads) {
        auto params = ggml_threadpool_params_default(setting.threads);
        std::vector<int> chosen, core_of(setting.threads, -1);
        for (auto core : cores) chosen.push_back(core.id);
        use_fast_cores(params, core_of, chosen);
        ggml_threadpool* pool = ggml_threadpool_new(&params);
        if (!pool) return false;
        if (loaded.threads) {
            if (loaded.scorer) loaded.scorer->use_threads(pool, setting.threads);
            ggml_threadpool_free(loaded.threads);
        } else {
            loaded.scorer = Scorer::open(path, loaded.model, pool, setting.threads);
        }
        loaded.threads = pool;
        loaded.core_of = std::move(core_of);
    }
    loaded.setting = setting;
    return true;
}

tune::Setting choose(Loaded& loaded, const char* path, const std::vector<tune::Core>& cores, bool tune) {
    const std::string file = std::string(path) + (loaded.fast ? ".fast.setting" : ".setting");
    tune::Setting setting;
    if (tune::read(file, cores, setting)) return setting;
    if (loaded.fast && !tune && tune::read(std::string(path) + ".setting", cores, setting)) return setting;
    const int count = static_cast<int>(cores.size());
    if (!tune || count < 2 || stop_now) return tune::baseline(count);

    const char* names[] = {"t-shirt", "sweater", "top", "jumper"};
    const char* colours[] = {"navy", "red", "green", "white"};
    const char* sizes[] = {"S", "M", "L", "XL"};
    std::vector<std::string> prompts;
    for (int i = 0; i < 32; i++) {
        prompts.push_back(std::string("Write a short, friendly product description from these details.\nProduct: name: ") +
                          names[i % 4] + "; material: cotton; colour: " + colours[i / 4 % 4] +
                          "; size: " + sizes[(i + i / 16) % 4] + "; feature: crew neck\nDescription:");
    }
    const std::vector<std::string> first(prompts.begin(), prompts.begin() + 16);
    loaded.deadline = tune::Clock::now() + tune::kLimit;
    using Trial = tune::Trial<std::vector<std::pair<int, std::string>>>;
    bool cold = true;
    auto measure = [&](tune::Setting candidate) -> Trial {
        if (!configure(loaded, path, cores, candidate) || loaded.stopped()) return {};
        std::vector<Row> rows;
        // Fault in the model pages before timing the default.
        if (cold && !run_rows(loaded, {prompts.front()}, 2, rows)) return {};
        constexpr int kWords = 8;
        const auto start = ggml_time_us();
        if (!run_rows(loaded, candidate.rows == 32 ? prompts : first, kWords, rows)) return {};
        const auto elapsed = ggml_time_us() - start;
        cold = false;
        Trial trial;
        int tokens = 0;
        for (const Row& row : rows) {
            if (row.tokens != kWords) return {};
            tokens += row.tokens;
            if (trial.answers.size() < first.size()) trial.answers.emplace_back(row.tokens, row.text);
        }
        if (elapsed > 0) trial.speed = tokens * 1e6 / elapsed;
        return trial;
    };
    bool save;
    setting = tune::search(count, measure, [] { return stop_now.load(); }, save);
    loaded.deadline = tune::Clock::time_point::max();
    if (!stop_now && save) tune::save(file, cores, setting);
    return setting;
}

// With `saved` it tries the NPU first, and keeps the prepared form there, because preparing takes about half a minute.
Loaded* open_model(const char* path, const char* saved, bool tune) {
    // Keep the NPU's four cores in their original clock order.
    auto cores = tune::strongest();
    if (saved) {
        auto params = ggml_threadpool_params_default(kThreads);
        std::vector<std::pair<long, int>> clocks;
        for (auto core : cores) if (core.frequency) clocks.emplace_back(-core.frequency, core.id);
        std::sort(clocks.begin(), clocks.end());
        std::vector<int> chosen;
        for (auto [clock, id] : clocks) chosen.push_back(id);
        std::vector<int> core_of(kThreads, -1);
        use_fast_cores(params, core_of, chosen);
        if (std::unique_ptr<Npu> npu = Npu::open(path, saved)) {
            llama_model_params only = llama_model_default_params();
            only.vocab_only = true;
            llama_model* model = llama_model_load_from_file(path, only);
            std::unique_ptr<Fast> fast = model ? Fast::open(path, model, npu.get()) : nullptr;
            if (fast && fast->configure(core_of, Npu::kRows)) return new Loaded{model, nullptr, nullptr, std::move(npu), std::move(fast), tune::kDefault, {}};
            if (model) llama_model_free(model);
        }
    }
    auto loaded = std::make_unique<Loaded>();
    // Keep Fast on the CPU opt-in until we have measured it on phones.
    const char* fast_cpu = std::getenv("EKIDO_FAST_CPU");
    if (fast_cpu && std::strcmp(fast_cpu, "1") == 0) {
        llama_model_params only = llama_model_default_params();
        only.vocab_only = true;
        if (llama_model* model = llama_model_load_from_file(path, only)) {
            loaded->fast = Fast::open(path, model, nullptr);
            if (loaded->fast) loaded->model = model;
            else llama_model_free(model);
        }
    }
    if (!loaded->model) loaded->model = llama_model_load_from_file(path, llama_model_default_params());
    if (!loaded->model) return nullptr;
    const auto setting = choose(*loaded, path, cores, tune);
    if (!configure(*loaded, path, cores, setting) && !configure(*loaded, path, cores, tune::baseline(static_cast<int>(cores.size())))) {
        llama_model_free(loaded->model);
        return nullptr;
    }
    return loaded.release();
}

}  // namespace

extern "C" {

JNIEXPORT jboolean JNICALL Java_xyz_ekido_app_Engine_supported(JNIEnv*, jclass) {
    // Read from the kernel, so nothing built for a newer chip runs before this answer.
    std::string text;
    if (FILE* file = std::fopen("/proc/cpuinfo", "r")) {
        char line[1024];
        while (std::fgets(line, sizeof(line), file) != nullptr) text += line;
        std::fclose(file);
    }
    return text.find("asimddp") != std::string::npos && text.find("fphp") != std::string::npos;
}

JNIEXPORT jlong JNICALL Java_xyz_ekido_app_Engine_load(JNIEnv* env, jclass, jstring path, jstring prepared, jboolean tune) {
    llama_log_set([](ggml_log_level, const char*, void*) {}, nullptr);
    llama_backend_init();
    const char* name = env->GetStringUTFChars(path, nullptr);
    const char* saved = prepared ? env->GetStringUTFChars(prepared, nullptr) : nullptr;
    Loaded* loaded = open_model(name, saved, tune);
    if (saved) env->ReleaseStringUTFChars(prepared, saved);
    env->ReleaseStringUTFChars(path, name);
    return reinterpret_cast<jlong>(loaded);
}

JNIEXPORT void JNICALL Java_xyz_ekido_app_Engine_free(JNIEnv*, jclass, jlong handle) {
    auto* loaded = reinterpret_cast<Loaded*>(handle);
    loaded->scorer.reset();
    loaded->fast.reset();
    if (loaded->threads) ggml_threadpool_free(loaded->threads);
    llama_model_free(loaded->model);
    delete loaded;
}

// How many rows it answers at its best speed: enough for every group on the NPU, or one group on the CPU.
JNIEXPORT jint JNICALL Java_xyz_ekido_app_Engine_rows(JNIEnv*, jclass, jlong handle) {
    const auto* loaded = reinterpret_cast<Loaded*>(handle);
    return loaded->npu ? Npu::kRows * groups : loaded->setting.rows;
}

JNIEXPORT jboolean JNICALL Java_xyz_ekido_app_Engine_npu(JNIEnv*, jclass, jlong handle) {
    return reinterpret_cast<Loaded*>(handle)->npu != nullptr;
}

JNIEXPORT void JNICALL Java_xyz_ekido_app_Engine_stop(JNIEnv*, jclass, jboolean stop) { stop_now = stop; }

// How many tokens the running call has written so far. It may be asked from another thread, but not after the model is freed. 0 with llama.cpp.
JNIEXPORT jint JNICALL Java_xyz_ekido_app_Engine_written(JNIEnv*, jclass, jlong handle) {
    const auto* loaded = reinterpret_cast<Loaded*>(handle);
    return loaded->fast ? loaded->fast->written.load(std::memory_order_relaxed) : 0;
}

// The answers as UTF-8, and in `tokens` how many words' pieces each one took. Null when stopped or when a row doesn't fit.
JNIEXPORT jobjectArray JNICALL Java_xyz_ekido_app_Engine_run(JNIEnv* env, jclass, jlong handle, jobjectArray prompts, jint max_tokens, jintArray tokens) {
    const int count = env->GetArrayLength(prompts);
    std::vector<std::string> texts(count);
    for (int i = 0; i < count; i++) {
        auto item = static_cast<jbyteArray>(env->GetObjectArrayElement(prompts, i));
        texts[i].resize(env->GetArrayLength(item));
        env->GetByteArrayRegion(item, 0, static_cast<jsize>(texts[i].size()), reinterpret_cast<jbyte*>(texts[i].data()));
        env->DeleteLocalRef(item);
    }
    std::vector<Row> rows;
    if (!run_rows(*reinterpret_cast<Loaded*>(handle), texts, max_tokens, rows)) return nullptr;
    jobjectArray out = env->NewObjectArray(count, env->FindClass("[B"), nullptr);
    for (int i = 0; i < count; i++) {
        const auto length = static_cast<jsize>(rows[i].text.size());
        jbyteArray item = env->NewByteArray(length);
        env->SetByteArrayRegion(item, 0, length, reinterpret_cast<const jbyte*>(rows[i].text.data()));
        env->SetObjectArrayElement(out, i, item);
        env->DeleteLocalRef(item);
        const jint used = rows[i].tokens;
        env->SetIntArrayRegion(tokens, i, 1, &used);
    }
    return out;
}

}  // extern "C"
