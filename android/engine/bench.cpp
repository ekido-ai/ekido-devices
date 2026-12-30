// Speed of a phone, without the app. Not part of the app.
//   ekidobench sweep <model.gguf>                                   tries threads and rows at once, and says what is fastest here
//   ekidobench <model.gguf> <threads> <rows at once> <words> <core mask in hex> [share]     one setup; every row has the same prompt length
//   ekidobench quantize <in.gguf> <out.gguf> <q4_0|q4_all|q8_0>
#include <sched.h>

#include <algorithm>
#include <chrono>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <string>
#include <thread>
#include <vector>

#include "ggml-cpu.h"
#include "llama.h"

static double now() { return std::chrono::duration<double>(std::chrono::steady_clock::now().time_since_epoch()).count(); }

static void add(llama_batch& b, llama_token t, int pos, const std::vector<llama_seq_id>& seqs, bool logits) {
    const int i = b.n_tokens++;
    b.token[i] = t, b.pos[i] = pos, b.n_seq_id[i] = static_cast<int>(seqs.size()), b.logits[i] = logits;
    std::copy(seqs.begin(), seqs.end(), b.seq_id[i]);
}

struct Result {
    int failed = 0;  // a step's number, or 0
    int prompt = 0;
    double read = 0, write = 0;       // seconds
    std::vector<llama_token> first;   // what the first row was answered, to see that a setting changes the speed only
};

// `cores`: one for every thread, as the app does it. Empty: Android decides.
static Result measure(llama_model* model, int threads, int rows, int words, bool share, const std::vector<int>& cores) {
    Result out;
    const llama_vocab* vocab = llama_model_get_vocab(model);
    const std::string head = "Write a short, friendly product description from these details.\nProduct: name: ";
    const std::string tail = "t-shirt; material: cotton; colour: navy; size: S; feature: crew neck\nDescription:";
    auto tokens = [&](const std::string& s) {
        std::vector<llama_token> found(s.size() + 8);
        found.resize(std::max(0, llama_tokenize(vocab, s.data(), static_cast<int>(s.size()), found.data(), static_cast<int>(found.size()), false, false)));
        return found;
    };
    const auto a = tokens(head), b = tokens(tail);
    const int prompt = out.prompt = static_cast<int>(a.size() + b.size());
    auto params = llama_context_default_params();
    params.n_ctx = (prompt + words + 63) / 64 * 64 * rows;
    params.n_seq_max = rows, params.n_batch = std::max(prompt * rows, 512), params.n_ubatch = 256;
    params.n_outputs_max = rows;
    params.n_threads = params.n_threads_batch = threads;
    params.kv_unified = share;
    llama_context* context = llama_init_from_model(model, params);
    if (!context) return out.failed = 4, out;
    auto tp = ggml_threadpool_params_default(threads);
    cpu_set_t before;
    sched_getaffinity(0, sizeof(before), &before);
    if (static_cast<int>(cores.size()) == threads) {
        // The library hands the cores to its helpers in order and leaves the last one to the thread that calls it.
        std::vector<int> sorted = cores;
        std::sort(sorted.begin(), sorted.end());
        cpu_set_t mine;
        CPU_ZERO(&mine);
        CPU_SET(sorted.back(), &mine);
        if (sched_setaffinity(0, sizeof(mine), &mine) == 0) {
            for (int core : sorted) tp.cpumask[core] = true;
            tp.strict_cpu = true;
        }
    }
    ggml_threadpool* pool = ggml_threadpool_new(&tp);
    llama_attach_threadpool(context, pool, pool);
    llama_batch batch = llama_batch_init(static_cast<int>(params.n_batch), 0, rows);

    const double start = now();
    std::vector<llama_seq_id> all(rows);
    for (int r = 0; r < rows; r++) all[r] = r;
    if (share) for (size_t i = 0; i < a.size(); i++) add(batch, a[i], static_cast<int>(i), all, false);
    std::vector<int> at(rows);
    for (int r = 0; r < rows; r++) {
        if (!share) for (size_t i = 0; i < a.size(); i++) add(batch, a[i], static_cast<int>(i), {r}, false);
        for (size_t i = 0; i < b.size(); i++) add(batch, b[i], static_cast<int>(a.size() + i), {r}, i + 1 == b.size());
        at[r] = batch.n_tokens - 1;
    }
    if (llama_decode(context, batch)) out.failed = 5;
    const double read = now();
    const int vocab_size = llama_vocab_n_tokens(vocab);
    for (int w = 0; w < words && !out.failed; w++) {
        std::vector<llama_token> next(rows);
        for (int r = 0; r < rows; r++) {
            const float* l = llama_get_logits_ith(context, at[r]);
            next[r] = static_cast<llama_token>(std::max_element(l, l + vocab_size) - l);
        }
        out.first.push_back(next[0]);
        batch.n_tokens = 0;
        for (int r = 0; r < rows; r++) at[r] = r, add(batch, next[r], prompt + w, {r}, true);
        if (llama_decode(context, batch)) out.failed = 6;
    }
    out.read = read - start, out.write = now() - read;
    llama_batch_free(batch);
    llama_free(context);
    ggml_threadpool_free(pool);
    sched_setaffinity(0, sizeof(before), &before);
    return out;
}

// The phone's cores, the strongest first. Android's own rating of a core says more than its clock: a slow kind of core can have a high one.
static std::vector<int> strongest() {
    std::vector<std::pair<long, int>> cores;
    for (int cpu = 0; cpu < 16; cpu++) {
        long rating = 0, hz = 0;
        const std::string base = "/sys/devices/system/cpu/cpu" + std::to_string(cpu);
        auto read = [&](const char* name, long& into) {
            if (FILE* file = std::fopen((base + name).c_str(), "r")) {
                if (std::fscanf(file, "%ld", &into) != 1) into = 0;
                std::fclose(file);
            }
        };
        read("/cpu_capacity", rating);
        read("/cpufreq/cpuinfo_max_freq", hz);
        if (rating || hz) cores.emplace_back(-(rating * 100'000'000 + hz), cpu), std::printf("core %d: rating %ld, %.2f GHz\n", cpu, rating, hz / 1e6);
    }
    std::sort(cores.begin(), cores.end());
    std::vector<int> found;
    for (const auto& core : cores) found.push_back(core.second);
    return found;
}

static int sweep(const char* path) {
    llama_model* model = llama_model_load_from_file(path, llama_model_default_params());
    if (!model) return std::fprintf(stderr, "can't open the model\n"), 3;
    const std::vector<int> cores = strongest();
    const int most = cores.empty() ? static_cast<int>(std::thread::hardware_concurrency()) : static_cast<int>(cores.size());
    constexpr int kWords = 24;
    std::vector<llama_token> right;
    double best = 0;
    int best_threads = 0, best_rows = 0;
    auto one = [&](int threads, int rows) {
        const std::vector<int> mine(cores.begin(), cores.begin() + std::min<size_t>(threads, cores.size()));
        const Result r = measure(model, threads, rows, kWords, true, mine);
        if (r.failed) return std::printf("%d threads, %2d rows: failed at step %d\n", threads, rows, r.failed), 0.0;
        if (right.empty()) right = r.first;
        const double speed = rows * kWords / r.write;
        std::printf("%d threads, %2d rows: %6.1f tokens/s, reading %6.0f/s, answers %s\n", threads, rows, speed, rows * r.prompt / r.read, r.first == right ? "same" : "DIFFERENT");
        std::fflush(stdout);
        std::this_thread::sleep_for(std::chrono::seconds(3));  // so one setting's heat isn't the next one's problem
        return speed;
    };
    for (int threads : {2, 3, 4, 6, 8}) {
        if (threads > most) continue;
        for (int rows : {8, 16, 32}) {
            const double speed = one(threads, rows);
            if (speed > best) best = speed, best_threads = threads, best_rows = rows;
        }
    }
    if (!best) return 7;
    std::printf("\nthe app today:  ");
    const double today = one(std::min(4, most), 16);
    std::printf("the best again: ");
    const double again = one(best_threads, best_rows);
    std::printf("\nBEST HERE: %d threads, %d rows. %.2f times the app's setting, measured one after the other.\n", best_threads, best_rows, today > 0 ? again / today : 0.0);
    llama_model_free(model);
    return 0;
}

int main(int argc, char** argv) {
    llama_log_set([](ggml_log_level, const char*, void*) {}, nullptr);
    llama_backend_init();
    if (argc == 3 && !strcmp(argv[1], "sweep")) return sweep(argv[2]);
    if (argc == 5 && !strcmp(argv[1], "quantize")) {
        auto p = llama_model_quantize_default_params();
        if (!strcmp(argv[4], "q4_all")) p.token_embedding_type = p.output_tensor_type = GGML_TYPE_Q4_0;  // the word list too
        p.ftype = strcmp(argv[4], "q8_0") ? LLAMA_FTYPE_MOSTLY_Q4_0 : LLAMA_FTYPE_MOSTLY_Q8_0;
        p.allow_requantize = true;
        return static_cast<int>(llama_model_quantize(argv[2], argv[3], &p));
    }
    if (argc < 6) return 2;
    const int threads = atoi(argv[2]), rows = atoi(argv[3]), words = atoi(argv[4]);
    const unsigned long mask = strtoul(argv[5], nullptr, 16);
    const bool share = argc > 6;
    cpu_set_t set;
    CPU_ZERO(&set);
    for (int i = 0; i < 16; i++) if (mask >> i & 1) CPU_SET(i, &set);
    sched_setaffinity(0, sizeof(set), &set);
    llama_model* model = llama_model_load_from_file(argv[1], llama_model_default_params());
    if (!model) return 3;
    const Result r = measure(model, threads, rows, words, share, {});
    if (r.failed) return r.failed;
    printf("threads %d rows %2d%s | prompt %4.0f/s | answer %5.1f/s | %5.0f rows/h at 20 words, %5.0f at %d\n", threads, rows, share ? " shared" : "", rows * r.prompt / r.read,
           rows * words / r.write, 3600.0 * rows / (r.read + r.write * 20 / words), 3600.0 * rows / (r.read + r.write), words);
    return 0;
}
