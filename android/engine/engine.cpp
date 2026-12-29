// The model engine for `xyz.ekido.app.Engine`: loads one model and answers a piece's rows side by side.
// Always takes the likeliest next word, like our own checkers, so two phones can be compared.

#include <jni.h>
#include <sched.h>

#include <algorithm>
#include <atomic>
#include <cstdio>
#include <cstdlib>
#include <string>
#include <utility>
#include <vector>

#include "ggml-cpu.h"
#include "llama.h"
#include "scorer.h"

namespace {

std::atomic<bool> stop_now{false};
constexpr int kSlots = 16;  // measured on a Cortex-A78 phone: 16 rows at once is the fastest, and 20 is several times slower
constexpr int kMaxContext = 16384;
constexpr int kThreads = 4;

// Keeps this thread, and the ones it starts, on the fastest cores. If Android doesn't allow it, nothing changes.
void use_fast_cores() {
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
    cpu_set_t set;
    CPU_ZERO(&set);
    for (int i = 0; i < kThreads; i++) CPU_SET(cores[i].second, &set);
    sched_setaffinity(0, sizeof(set), &set);
}

// The model and its helper threads. Without threads of its own, llama.cpp starts new ones for every word, which was up to 2.5 times slower on a phone.
struct Loaded {
    llama_model* model;
    ggml_threadpool* threads;
    std::unique_ptr<Scorer> scorer;  // null: score every word
};

struct Row {
    std::vector<llama_token> prompt;
    std::string text;
    int tokens = 0;
    int logits = -1;  // where this row's next word is in the last batch
    bool done = false;
};

void add(llama_batch& batch, llama_token token, int pos, int first, int count, bool logits) {
    const int i = batch.n_tokens++;
    batch.token[i] = token;
    batch.pos[i] = pos;
    batch.n_seq_id[i] = count;
    for (int k = 0; k < count; k++) batch.seq_id[i][k] = first + k;
    batch.logits[i] = logits;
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
    while (batch.n_tokens > 0) {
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
    if (std::getenv("EKIDO_TIMES")) std::fprintf(stderr, "[%d rows, %d words, first %d shared: reading %.2f s, writing %.2f s, of it scoring %.2f s]\n", count, total, same, read / 1e6, (ggml_time_us() - start - read) / 1e6, scoring / 1e6);
    llama_batch_free(batch);
    llama_free(context);
    return ok;
}

Loaded* open_model(const char* path) {
    llama_model* model = llama_model_load_from_file(path, llama_model_default_params());
    if (model == nullptr) return nullptr;
    use_fast_cores();
    ggml_threadpool_params params = ggml_threadpool_params_default(kThreads);
    ggml_threadpool* threads = ggml_threadpool_new(&params);
    if (threads == nullptr) {
        llama_model_free(model);
        return nullptr;
    }
    return new Loaded{model, threads, Scorer::open(path, model, threads, kThreads)};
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

JNIEXPORT jlong JNICALL Java_xyz_ekido_app_Engine_load(JNIEnv* env, jclass, jstring path) {
    llama_log_set([](ggml_log_level, const char*, void*) {}, nullptr);
    llama_backend_init();
    const char* name = env->GetStringUTFChars(path, nullptr);
    Loaded* loaded = open_model(name);
    env->ReleaseStringUTFChars(path, name);
    return reinterpret_cast<jlong>(loaded);
}

JNIEXPORT void JNICALL Java_xyz_ekido_app_Engine_free(JNIEnv*, jclass, jlong handle) {
    auto* loaded = reinterpret_cast<Loaded*>(handle);
    loaded->scorer.reset();
    ggml_threadpool_free(loaded->threads);
    llama_model_free(loaded->model);
    delete loaded;
}

JNIEXPORT void JNICALL Java_xyz_ekido_app_Engine_stop(JNIEnv*, jclass, jboolean stop) { stop_now = stop; }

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
