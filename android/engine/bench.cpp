// Speed of one setup on a phone, without the app. Not part of the app.
//   bench <model.gguf> <threads> <rows at once> <words> <core mask in hex> [share]     every row has the same prompt length
//   bench quantize <in.gguf> <out.gguf> <q4_0|q4_all|q8_0>
#include <sched.h>

#include <algorithm>
#include <chrono>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <string>
#include <vector>

#include "ggml-cpu.h"
#include "llama.h"

static double now() { return std::chrono::duration<double>(std::chrono::steady_clock::now().time_since_epoch()).count(); }

static void add(llama_batch& b, llama_token t, int pos, const std::vector<llama_seq_id>& seqs, bool logits) {
    const int i = b.n_tokens++;
    b.token[i] = t, b.pos[i] = pos, b.n_seq_id[i] = static_cast<int>(seqs.size()), b.logits[i] = logits;
    std::copy(seqs.begin(), seqs.end(), b.seq_id[i]);
}

int main(int argc, char** argv) {
    llama_log_set([](ggml_log_level, const char*, void*) {}, nullptr);
    llama_backend_init();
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
    const llama_vocab* vocab = llama_model_get_vocab(model);
    const std::string head = "Write a short, friendly product description from these details.\nProduct: name: ";
    const std::string tail = "t-shirt; material: cotton; colour: navy; size: S; feature: crew neck\nDescription:";
    auto tokens = [&](const std::string& s) {
        std::vector<llama_token> out(s.size() + 8);
        out.resize(std::max(0, llama_tokenize(vocab, s.data(), static_cast<int>(s.size()), out.data(), static_cast<int>(out.size()), false, false)));
        return out;
    };
    const auto a = tokens(head), b = tokens(tail);
    const int prompt = static_cast<int>(a.size() + b.size());
    auto params = llama_context_default_params();
    params.n_ctx = (prompt + words + 63) / 64 * 64 * rows;
    params.n_seq_max = rows, params.n_batch = std::max(prompt * rows, 512), params.n_ubatch = 256;
    params.n_outputs_max = rows;
    params.n_threads = params.n_threads_batch = threads;
    params.kv_unified = share;
    llama_context* context = llama_init_from_model(model, params);
    if (!context) return 4;
    auto tp = ggml_threadpool_params_default(threads);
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
    if (llama_decode(context, batch)) return 5;
    const double read = now();
    const int vocab_size = llama_vocab_n_tokens(vocab);
    for (int w = 0; w < words; w++) {
        std::vector<llama_token> next(rows);
        for (int r = 0; r < rows; r++) {
            const float* l = llama_get_logits_ith(context, at[r]);
            next[r] = static_cast<llama_token>(std::max_element(l, l + vocab_size) - l);
        }
        batch.n_tokens = 0;
        for (int r = 0; r < rows; r++) at[r] = r, add(batch, next[r], prompt + w, {r}, true);
        if (llama_decode(context, batch)) return 6;
    }
    const double end = now();
    printf("threads %d rows %2d%s | prompt %4.0f/s | answer %5.1f/s | %5.0f rows/h at 20 words, %5.0f at %d\n", threads, rows, share ? " shared" : "", rows * prompt / (read - start),
           rows * words / (end - read), 3600.0 * rows / (read - start + (end - read) * 20 / words), 3600.0 * rows / (end - start), words);
    return 0;
}
