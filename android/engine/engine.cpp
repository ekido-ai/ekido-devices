// The model engine for `xyz.ekido.app.Engine`: loads one model and answers a piece's rows side by side.
// Always takes the likeliest next word, like our own checkers, so two phones can be compared.

#include <jni.h>
#include <sched.h>

#include <algorithm>
#include <atomic>
#include <cstdio>
#include <string>
#include <utility>
#include <vector>

#include "ggml-cpu.h"
#include "llama.h"

namespace {

std::atomic<bool> stop_now{false};
constexpr int kSlots = 8;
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
};

struct Row {
    std::vector<llama_token> prompt;
    std::string text;
    int tokens = 0;
    int logits = -1;  // where this row's next word is in the last batch
    bool done = false;
};

void add(llama_batch& batch, llama_token token, int pos, int seq, bool logits) {
    const int i = batch.n_tokens++;
    batch.token[i] = token;
    batch.pos[i] = pos;
    batch.n_seq_id[i] = 1;
    batch.seq_id[i][0] = seq;
    batch.logits[i] = logits;
}

bool answer(const Loaded& loaded, Row* rows, int count, int max_tokens) {
    const llama_vocab* vocab = llama_model_get_vocab(loaded.model);
    const int words = llama_vocab_n_tokens(vocab);
    int longest = 0, total = 0;
    for (int i = 0; i < count; i++) {
        longest = std::max(longest, static_cast<int>(rows[i].prompt.size()));
        total += static_cast<int>(rows[i].prompt.size());
    }
    const int per_row = (longest + max_tokens + 63) / 64 * 64;
    if (longest == 0 || per_row * count > kMaxContext) return false;

    llama_context_params params = llama_context_default_params();
    params.n_ctx = per_row * count;
    params.n_seq_max = count;
    params.n_batch = std::max(total, count);
    params.n_ubatch = std::min(512, static_cast<int>(params.n_batch));
    params.n_threads = params.n_threads_batch = kThreads;
    params.abort_callback = [](void*) { return stop_now.load(); };
    llama_context* context = llama_init_from_model(loaded.model, params);
    if (context == nullptr) return false;
    llama_attach_threadpool(context, loaded.threads, loaded.threads);
    llama_batch batch = llama_batch_init(static_cast<int>(params.n_batch), 0, 1);

    for (int i = 0; i < count; i++) {
        const int size = static_cast<int>(rows[i].prompt.size());
        for (int at = 0; at < size; at++) add(batch, rows[i].prompt[at], at, i, at == size - 1);
        rows[i].logits = batch.n_tokens - 1;
    }
    bool ok = true;
    while (batch.n_tokens > 0) {
        if (stop_now || llama_decode(context, batch) != 0) {
            ok = false;
            break;
        }
        batch.n_tokens = 0;
        for (int i = 0; i < count; i++) {
            Row& row = rows[i];
            if (row.done) continue;
            const float* logits = llama_get_logits_ith(context, row.logits);
            const llama_token next = static_cast<llama_token>(std::max_element(logits, logits + words) - logits);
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
            add(batch, next, static_cast<int>(row.prompt.size()) + row.tokens - 1, i, true);
        }
    }
    llama_batch_free(batch);
    llama_free(context);
    return ok;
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
    llama_model* model = llama_model_load_from_file(name, llama_model_default_params());
    env->ReleaseStringUTFChars(path, name);
    if (model == nullptr) return 0;
    use_fast_cores();
    ggml_threadpool_params params = ggml_threadpool_params_default(kThreads);
    ggml_threadpool* threads = ggml_threadpool_new(&params);
    if (threads == nullptr) {
        llama_model_free(model);
        return 0;
    }
    return reinterpret_cast<jlong>(new Loaded{model, threads});
}

JNIEXPORT void JNICALL Java_xyz_ekido_app_Engine_free(JNIEnv*, jclass, jlong handle) {
    auto* loaded = reinterpret_cast<Loaded*>(handle);
    ggml_threadpool_free(loaded->threads);
    llama_model_free(loaded->model);
    delete loaded;
}

JNIEXPORT void JNICALL Java_xyz_ekido_app_Engine_stop(JNIEnv*, jclass, jboolean stop) { stop_now = stop; }

// The answers as UTF-8, and in `tokens` how many words' pieces each one took. Null when stopped or when a row doesn't fit.
JNIEXPORT jobjectArray JNICALL Java_xyz_ekido_app_Engine_run(JNIEnv* env, jclass, jlong handle, jobjectArray prompts, jint max_tokens, jintArray tokens) {
    const auto& loaded = *reinterpret_cast<Loaded*>(handle);
    const llama_vocab* vocab = llama_model_get_vocab(loaded.model);
    const int count = env->GetArrayLength(prompts);
    std::vector<Row> rows(count);
    for (int i = 0; i < count; i++) {
        auto item = static_cast<jbyteArray>(env->GetObjectArrayElement(prompts, i));
        const int length = env->GetArrayLength(item);
        std::string text(length, '\0');
        env->GetByteArrayRegion(item, 0, length, reinterpret_cast<jbyte*>(text.data()));
        env->DeleteLocalRef(item);
        rows[i].prompt.resize(length + 8);
        // Control words written inside a row stay plain text.
        const int size = llama_tokenize(vocab, text.data(), length, rows[i].prompt.data(), length + 8, true, false);
        if (size <= 0) return nullptr;
        rows[i].prompt.resize(size);
    }
    for (int from = 0; from < count; from += kSlots) {
        if (!answer(loaded, &rows[from], std::min(kSlots, count - from), max_tokens)) return nullptr;
    }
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
