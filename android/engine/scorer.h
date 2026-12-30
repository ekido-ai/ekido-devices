// Scores only the words an answer is likely to use.
//
// The model's last step scores every word it knows (151,936 for Qwen), for every word it writes, and on a phone that is a
// large part of the work. This keeps the most common entries, every whole English word, the control words, and every word that
// appears in the rows themselves. With only the 32,000 most common entries, answers lost ordinary words like "elegance".
// The input is not touched: the model still reads every word it knows.
// The list depends only on the model and on the rows answered together, so two phones given the same rows use the same list.

#pragma once

#include <algorithm>
#include <cstdio>
#include <cstring>
#include <memory>
#include <vector>

#include "ggml-backend.h"
#include "ggml-cpu.h"
#include "ggml.h"
#include "gguf.h"
#include "llama.h"

class Scorer {
   public:
    static inline int common = 64000;  // the list is sorted by how common an entry is

    // Null when this model can't be read this way; the engine then scores every word.
    static std::unique_ptr<Scorer> open(const char* path, const llama_model* model, ggml_threadpool* threads, int n_threads) {
        std::unique_ptr<Scorer> made(new Scorer());
        return made->load(path, model, threads, n_threads) ? std::move(made) : nullptr;
    }

    ~Scorer() {
        if (extra_buffer_) ggml_backend_buffer_free(extra_buffer_);
        if (extra_) ggml_free(extra_);
        if (common_buffer_) ggml_backend_buffer_free(common_buffer_);
        if (common_) ggml_free(common_);
        if (backend_) ggml_backend_free(backend_);
        if (file_) std::fclose(file_);
    }

    void use_threads(ggml_threadpool* threads, int count) {
        ggml_backend_cpu_set_n_threads(backend_, count);
        ggml_backend_cpu_set_threadpool(backend_, threads);
    }

    bool covers(llama_token token) const { return std::binary_search(common_words_.begin(), common_words_.end(), token); }

    // Adds the rows' own less common words. Call before `best`, once per group of rows.
    bool prepare(std::vector<llama_token> tokens) {
        tokens.erase(std::remove_if(tokens.begin(), tokens.end(), [this](llama_token t) { return covers(t); }), tokens.end());
        std::sort(tokens.begin(), tokens.end());
        tokens.erase(std::unique(tokens.begin(), tokens.end()), tokens.end());
        if (extra_buffer_) ggml_backend_buffer_free(extra_buffer_);
        if (extra_) ggml_free(extra_);
        extra_buffer_ = nullptr;
        extra_ = nullptr;
        extra_words_ = std::move(tokens);
        if (extra_words_.empty()) return true;
        extra_ = ggml_init({ggml_tensor_overhead() * 2, nullptr, true});
        extra_rows_ = ggml_new_tensor_2d(extra_, type_, size_, static_cast<int64_t>(extra_words_.size()));
        extra_buffer_ = ggml_backend_alloc_ctx_tensors_from_buft(extra_, ggml_backend_cpu_buffer_type());
        return extra_buffer_ != nullptr && fill(extra_rows_, extra_words_);
    }

    // The likeliest word for each of `count` rows. `states` holds what the model ended with, size() numbers a row.
    bool best(const std::vector<float>& states, int count, std::vector<llama_token>& out) {
        ggml_context* ctx = ggml_init({ggml_tensor_overhead() * 8 + ggml_graph_overhead(), nullptr, true});
        ggml_tensor* in = ggml_new_tensor_2d(ctx, GGML_TYPE_F32, size_, count);
        ggml_tensor* common = ggml_mul_mat(ctx, common_rows_, in);
        ggml_tensor* extra = extra_ ? ggml_mul_mat(ctx, extra_rows_, in) : nullptr;
        ggml_cgraph* graph = ggml_new_graph(ctx);
        ggml_build_forward_expand(graph, common);
        if (extra) ggml_build_forward_expand(graph, extra);
        ggml_backend_buffer_t buffer = ggml_backend_alloc_ctx_tensors_from_buft(ctx, ggml_backend_cpu_buffer_type());
        bool ok = buffer != nullptr;
        if (ok) {
            std::memcpy(in->data, states.data(), ggml_nbytes(in));
            ok = ggml_backend_graph_compute(backend_, graph) == GGML_STATUS_SUCCESS;
        }
        out.assign(count, 0);
        for (int i = 0; ok && i < count; i++) {
            float top = 0;
            pick(static_cast<const float*>(common->data) + i * common->ne[0], common_words_, true, top, out[i]);
            if (extra) pick(static_cast<const float*>(extra->data) + i * extra->ne[0], extra_words_, false, top, out[i]);
        }
        if (buffer) ggml_backend_buffer_free(buffer);
        ggml_free(ctx);
        return ok;
    }

    int size() const { return static_cast<int>(size_); }

    // The list: the most common entries, whole words and control words. The fast layout works on groups of rows, so its length is
    // a multiple of 16; a repeated entry changes nothing.
    static std::vector<llama_token> likely(const llama_vocab* vocab) {
        std::vector<llama_token> list;
        for (llama_token t = 0; t < llama_vocab_n_tokens(vocab); t++) {
            if (t < common || llama_vocab_is_control(vocab, t) || llama_vocab_is_eog(vocab, t) || whole_word(llama_vocab_get_text(vocab, t))) list.push_back(t);
        }
        while (list.size() % 16 != 0) list.push_back(list.back());
        return list;
    }

   private:
    Scorer() = default;

    // A space ("\u0120" in this kind of list) and then only letters, at most the first one a capital.
    static bool whole_word(const char* text) {
        if (text == nullptr || std::strncmp(text, "\xC4\xA0", 2) != 0) return false;
        const char* letter = text + 2;
        if (*letter >= 'A' && *letter <= 'Z') letter++;
        const char* rest = letter;
        while (*rest >= 'a' && *rest <= 'z') rest++;
        return rest > letter && *rest == 0;
    }

    static void pick(const float* scores, const std::vector<llama_token>& words, bool first, float& top, llama_token& word) {
        const auto at = std::max_element(scores, scores + words.size()) - scores;
        // On a tie the lower number wins, as it does when every word is scored.
        if (first || scores[at] > top || (scores[at] == top && words[at] < word)) {
            top = scores[at];
            word = words[at];
        }
    }

    bool load(const char* path, const llama_model* model, ggml_threadpool* threads, int n_threads) {
        const llama_vocab* vocab = llama_model_get_vocab(model);
        const int words = llama_vocab_n_tokens(vocab);
        ggml_context* names = nullptr;
        gguf_context* file = gguf_init_from_file(path, {true, &names});
        if (file == nullptr) return false;
        const char* name = gguf_find_tensor(file, "output.weight") >= 0 ? "output.weight" : "token_embd.weight";
        const int64_t id = gguf_find_tensor(file, name);
        const ggml_tensor* source = id >= 0 ? ggml_get_tensor(names, name) : nullptr;
        // A model whose scores are also shifted by a bias needs every word's own; none of ours has one.
        const bool usable = source != nullptr && source->ne[1] == words && gguf_find_tensor(file, "output.bias") < 0;
        if (usable) {
            type_ = source->type;
            size_ = source->ne[0];
            start_ = gguf_get_data_offset(file) + gguf_get_tensor_offset(file, id);
        }
        gguf_free(file);
        ggml_free(names);
        if (!usable) return false;
        file_ = std::fopen(path, "rb");
        backend_ = ggml_backend_cpu_init();
        if (file_ == nullptr || backend_ == nullptr) return false;
        use_threads(threads, n_threads);

        common_words_ = likely(vocab);
        common_ = ggml_init({ggml_tensor_overhead() * 8, nullptr, true});
        common_rows_ = ggml_new_tensor_2d(common_, type_, size_, static_cast<int64_t>(common_words_.size()));
        common_buffer_ = place(common_, common_rows_);
        return common_buffer_ != nullptr && fill(common_rows_, common_words_);
    }

    // In the layout made for this chip when there is one, otherwise in plain memory.
    ggml_backend_buffer_t place(ggml_context* ctx, ggml_tensor* rows) {
        ggml_backend_dev_t device = ggml_backend_get_device(backend_);
        auto get = reinterpret_cast<ggml_backend_dev_get_extra_bufts_t>(
            ggml_backend_reg_get_proc_address(ggml_backend_dev_backend_reg(device), "ggml_backend_dev_get_extra_bufts"));
        for (auto* type = get ? get(device) : nullptr; type != nullptr && *type != nullptr; type++) {
            ggml_backend_buffer_t buffer = ggml_backend_buft_alloc_buffer(*type, ggml_backend_buft_get_alloc_size(*type, rows));
            if (buffer == nullptr) continue;
            ggml_backend_buffer_set_usage(buffer, GGML_BACKEND_BUFFER_USAGE_WEIGHTS);
            ggml_tallocr place_at = ggml_tallocr_new(buffer);
            ggml_tensor* in = ggml_new_tensor_2d(ctx, GGML_TYPE_F32, size_, 1);
            if (ggml_tallocr_alloc(&place_at, rows) == GGML_STATUS_SUCCESS) {
                ggml_context* probe = ggml_init({ggml_tensor_overhead() * 2, nullptr, true});
                const bool works = ggml_backend_supports_op(backend_, ggml_mul_mat(probe, rows, in)) && rows->extra != nullptr;
                ggml_free(probe);
                if (works) return buffer;
            }
            ggml_backend_buffer_free(buffer);
            rows->buffer = nullptr;
            rows->data = nullptr;
            rows->extra = nullptr;
        }
        ggml_backend_buffer_t buffer = ggml_backend_buft_alloc_buffer(ggml_backend_cpu_buffer_type(), ggml_nbytes(rows) + 64);
        if (buffer == nullptr) return nullptr;
        ggml_tallocr place_at = ggml_tallocr_new(buffer);
        return ggml_tallocr_alloc(&place_at, rows) == GGML_STATUS_SUCCESS ? buffer : nullptr;
    }

    bool fill(ggml_tensor* rows, const std::vector<llama_token>& words) {
        const size_t row = ggml_row_size(type_, size_);
        std::vector<char> data(row * words.size());
        for (size_t from = 0; from < words.size();) {
            // Words next to each other are read in one go.
            size_t to = from + 1;
            while (to < words.size() && words[to] == words[to - 1] + 1) to++;
            if (fseeko(file_, static_cast<off_t>(start_ + row * words[from]), SEEK_SET) != 0) return false;
            if (std::fread(&data[from * row], row, to - from, file_) != to - from) return false;
            from = to;
        }
        ggml_backend_tensor_set(rows, data.data(), 0, data.size());
        return true;
    }

    std::FILE* file_ = nullptr;
    ggml_backend_t backend_ = nullptr;
    ggml_type type_ = GGML_TYPE_F32;
    int64_t size_ = 0;
    uint64_t start_ = 0;
    std::vector<llama_token> common_words_, extra_words_;
    ggml_context *common_ = nullptr, *extra_ = nullptr;
    ggml_tensor *common_rows_ = nullptr, *extra_rows_ = nullptr;
    ggml_backend_buffer_t common_buffer_ = nullptr, extra_buffer_ = nullptr;
};
