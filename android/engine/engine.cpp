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

namespace {

std::atomic<bool> stop_now{false};

// Times only, never what a row says: in the phone's log for the app, and on screen for the test tool.
template <typename... T>
void report(const char* format, T... values) {
    __android_log_print(ANDROID_LOG_INFO, "ekido-engine", format, values...);
    if (std::getenv("EKIDO_TIMES")) { std::fprintf(stderr, format, values...); std::fputc('\n', stderr); }
}
constexpr int kSlots = 16;  // measured on a Cortex-A78 phone: 16 rows at once is the fastest, and 20 is several times slower
constexpr int kMaxContext = 16384;
constexpr int kThreads = 4;
int groups = 2;  // of rows, with the NPU: one is on the CPU while another is on the NPU

int core_of[kThreads] = {-1, -1, -1, -1};  // of each thread of a group; 0 is the one that calls the library

bool stay_on(int core) {
    cpu_set_t set;
    CPU_ZERO(&set);
    CPU_SET(core, &set);
    return sched_setaffinity(0, sizeof(set), &set) == 0;
}

// Gives this thread and each helper a fast core of its own. Android otherwise wakes a helper on the core of the thread that woke it,
// and the two then wait for each other: one step took 5 ms instead of a fraction of one. If Android doesn't allow it, nothing changes.
void use_fast_cores(ggml_threadpool_params& params) {
    std::vector<std::pair<long, int>> cores;
    for (int cpu = 0; cpu < 16; cpu++) {
        const std::string path = "/sys/devices/system/cpu/cpu" + std::to_string(cpu) + "/cpufreq/cpuinfo_max_freq";
        if (FILE* file = std::fopen(path.c_str(), "r")) {
            long hz = 0;
            if (std::fscanf(file, "%ld", &hz) == 1) cores.emplace_back(-hz, cpu);
            std::fclose(file);
        }
    }
    if (cores.size() < kThreads) return;
    std::sort(cores.begin(), cores.end());
    // The library hands the cores to the helpers in order and leaves the last one to the thread that calls it.
    int chosen[kThreads];
    for (int i = 0; i < kThreads; i++) chosen[i] = cores[i].second;
    std::sort(chosen, chosen + kThreads);
    if (!stay_on(chosen[kThreads - 1])) return;
    for (int i = 0; i < kThreads; i++) {
        core_of[i] = chosen[(i + kThreads - 1) % kThreads];
        params.cpumask[chosen[i]] = true;
    }
    params.strict_cpu = true;
}

// Android forgets which cores the threads chose whenever the app comes to the front or leaves it. So every thread of a group takes its
// core again from time to time; it costs a small fraction of a millisecond.
void take_cores(ggml_threadpool* threads) {
    if (core_of[0] < 0) return;
    alignas(16) char memory[16384];
    ggml_context* ctx = ggml_init({sizeof(memory), memory, false});
    if (ctx == nullptr) return;
    ggml_tensor* one = ggml_new_tensor_1d(ctx, GGML_TYPE_F32, 1);
    ggml_set_f32(one, 0);
    ggml_cgraph* graph = ggml_new_graph_custom(ctx, 4, false);
    ggml_build_forward_expand(graph, ggml_map_custom1(ctx, one, [](ggml_tensor*, const ggml_tensor*, int thread, int, void*) { stay_on(core_of[thread]); }, GGML_N_TASKS_MAX, nullptr));
    ggml_cplan plan = ggml_graph_plan(graph, kThreads, threads);
    std::vector<uint8_t> work(plan.work_size);
    plan.work_data = work.data();
    ggml_graph_compute(graph, &plan);
    ggml_free(ctx);
}

// The model and its helper threads. Without threads of its own, llama.cpp starts new ones for every word, which was up to 2.5 times slower on a phone.
struct Loaded {
    llama_model* model;
    ggml_threadpool* threads;
    std::unique_ptr<Scorer> scorer;  // null: score every word
    std::unique_ptr<Npu> npu;        // null: the CPU does everything
    std::unique_ptr<Fast> fast;      // with the NPU: does all the work, and `model` only knows the words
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
    params.n_threads = params.n_threads_batch = kThreads;
    params.abort_callback = [](void*) { return stop_now.load(); };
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
        if (step % 16 == 0) take_cores(loaded.threads);
        if (stop_now || llama_decode(context, batch) != 0) {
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

bool answer_on_npu(const Loaded& loaded, std::vector<Row>& rows, int max_tokens) {
    const auto start = ggml_time_us();
    const bool ok = loaded.fast->answer(rows, max_tokens, stop_now, groups);
    const double seconds = (ggml_time_us() - start) / 1e6;
    int tokens = 0;
    for (const Row& row : rows) tokens += row.tokens;
    report("[%d rows, %d steps: %.1f s, %.0f tokens/s; NPU %.1f s; cores: %.0f%% waiting, %.0f%% choosing words]", int(rows.size()), loaded.fast->steps, seconds, tokens / seconds,
           loaded.fast->npu_seconds, 25 * loaded.fast->wait_seconds / seconds, 25 * loaded.fast->score_seconds / seconds);
    return ok;
}

// With `saved` it tries the NPU first, and keeps the prepared form there, because preparing takes about half a minute.
Loaded* open_model(const char* path, const char* saved = nullptr) {
    ggml_threadpool_params params = ggml_threadpool_params_default(kThreads);
    use_fast_cores(params);
    if (std::unique_ptr<Npu> npu = saved ? Npu::open(path, saved) : nullptr) {
        llama_model_params only = llama_model_default_params();
        only.vocab_only = true;
        llama_model* model = llama_model_load_from_file(path, only);
        std::unique_ptr<Fast> fast = model ? Fast::open(path, model, *npu, {core_of, core_of + kThreads}) : nullptr;
        if (fast) return new Loaded{model, nullptr, nullptr, std::move(npu), std::move(fast)};
        if (model) llama_model_free(model);
    }
    llama_model* model = llama_model_load_from_file(path, llama_model_default_params());
    if (model == nullptr) return nullptr;
    ggml_threadpool* threads = ggml_threadpool_new(&params);
    if (threads == nullptr) {
        llama_model_free(model);
        return nullptr;
    }
    return new Loaded{model, threads, Scorer::open(path, model, threads, kThreads), nullptr, nullptr};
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
    if (loaded.fast) return answer_on_npu(loaded, rows, max_tokens);
    for (int from = 0; from < count;) {
        // As many rows as fit, at most kSlots.
        int n = 0, words = 0;
        while (n < kSlots && from + n < count) {
            words += static_cast<int>(rows[from + n].prompt.size()) + max_tokens;
            if (words > kMaxContext) break;
            n++;
        }
        if (n == 0 || !answer(loaded, &rows[from], n, max_tokens)) return false;
        from += n;
    }
    return true;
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

JNIEXPORT jlong JNICALL Java_xyz_ekido_app_Engine_load(JNIEnv* env, jclass, jstring path, jstring prepared) {
    llama_log_set([](ggml_log_level, const char*, void*) {}, nullptr);
    llama_backend_init();
    const char* name = env->GetStringUTFChars(path, nullptr);
    const char* saved = prepared ? env->GetStringUTFChars(prepared, nullptr) : nullptr;
    Loaded* loaded = open_model(name, saved);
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
    return reinterpret_cast<Loaded*>(handle)->npu ? Npu::kRows * groups : kSlots;
}

JNIEXPORT void JNICALL Java_xyz_ekido_app_Engine_stop(JNIEnv*, jclass, jboolean stop) { stop_now = stop; }

// How many tokens the running call has written so far. It may be asked from another thread, but not after the model is freed. 0 on the CPU alone.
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
