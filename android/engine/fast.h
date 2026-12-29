// Answers many rows at once with the CPU and the NPU working at the same time.
//
// The NPU does the big block of every layer (npu.h). The CPU does the rest: attention, the small multiplications and the choice
// of the next word. A general engine runs a layer as some 25 small steps and all cores wait for each other after each one, which
// took a third of their time. Here a core takes eight rows through everything a layer needs from it, then takes the next eight.
//
// The rows are in groups of Npu::kRows. While the NPU has one group, the cores work on another. Work for the NPU goes first, and
// choosing words, which nothing waits for as urgently, fills the gaps.
//
// Made for one kind of model: Qwen2 with 8-bit weights. open() returns null for anything else.

#pragma once

#include <arm_neon.h>

#include <algorithm>
#include <atomic>
#include <chrono>
#include <cmath>
#include <condition_variable>
#include <cstring>
#include <memory>
#include <mutex>
#include <string>
#include <thread>
#include <vector>

#include "ggml.h"
#include "gguf.h"
#include "kai/ukernels/matmul/matmul_clamp_f32_qai8dxp_qsi8cxp/kai_matmul_clamp_f32_qai8dxp4x4_qsi8cxp4x4_16x4_neon_dotprod.h"
#include "kai/ukernels/matmul/pack/kai_lhs_quant_pack_qai8dxp_f32.h"
#include "kai/ukernels/matmul/pack/kai_rhs_pack_nxk_qsi8cxp_qsi8cx_neon.h"
#include "llama.h"
#include "npu.h"
#include "scorer.h"

struct Row {
    std::vector<llama_token> prompt;
    std::string text;
    int tokens = 0;
    int logits = -1;  // where this row's next word is in the last batch
    bool done = false;
};

class Fast {
   public:
    static constexpr int kRows = Npu::kRows, kChunk = 8, kWords = 512, kMost = 4;

    static std::unique_ptr<Fast> open(const char* path, const llama_model* model, Npu& npu, const std::vector<int>& cores) {
        std::unique_ptr<Fast> made(new Fast(npu, llama_model_get_vocab(model), cores));
        return made->load(path) ? std::move(made) : nullptr;
    }

    ~Fast() { if (file_) std::fclose(file_); }

    // False when stopped, when the NPU failed, or when a row is too long.
    bool answer(std::vector<Row>& rows, int max_tokens, const std::atomic<bool>& stop, int groups) {
        rows_ = &rows;
        max_tokens_ = max_tokens;
        stop_ = &stop;
        waiting_ = 0;
        failed_ = false;
        int longest = 0;
        same_ = int(rows[0].prompt.size()) - 1;
        std::vector<llama_token> used;
        for (const Row& row : rows) {
            // The rows of a run start with the same instruction. It is read once and copied to every row.
            same_ = std::min(same_, int(row.prompt.size()) - 1);
            same_ = int(std::mismatch(row.prompt.begin(), row.prompt.begin() + same_, rows[0].prompt.begin()).first - row.prompt.begin());
            longest = std::max(longest, int(row.prompt.size()));
            used.insert(used.end(), row.prompt.begin(), row.prompt.end());
        }
        room_ = (longest + max_tokens + 7) / 8 * 8;
        if (room_ > 1024 || !add_words(std::move(used))) return false;
        make_turns();
        const int count = int(rows.size());
        groups = std::clamp((count + kRows - 1) / kRows, 1, std::min(groups, kMost));
        slots_ = std::min((count + groups - 1) / groups, kRows);
        const size_t one = size_t(room_) * layers_ * kv_heads_ * head_ * 2;
        if (first_.size() < one) first_.resize(one);
        groups_.resize(std::max<size_t>(groups_.size(), groups));
        for (auto& g : groups_) if (g) { g->state = kEnded; g->busy = 0; }
        for (int g = 0; g < groups; g++) {
            if (!groups_[g]) groups_[g].reset(new Group(*this));
            // Not set to zero: most of it is only touched when it is needed.
            if (groups_[g]->memory_size < one * slots_) {
                groups_[g]->memory.reset(new float16_t[one * slots_]);
                groups_[g]->memory_size = one * slots_;
            }
        }
        if (same_ > 0 && !read_same()) return false;
        npu_seconds = score_seconds = wait_seconds = 0;
        steps = 0;
        written = 0;
        active_ = groups;
        order_ = 0;
        for (int g = 0; g < groups; g++) {
            for (int s = 0; s < slots_; s++) fill(*groups_[g], s);
            for (int s = slots_; s < kRows; s++) groups_[g]->slot[s].row = -1;
            begin(*groups_[g]);
        }
        std::vector<std::thread> threads;
        threads.emplace_back([this] { feed(); });
        for (size_t i = 1; i < cores_.size(); i++) threads.emplace_back([this, i] { work(int(i)); });
        work(0);
        for (std::thread& t : threads) t.join();
        return !failed_ && !stop;
    }

    double npu_seconds = 0, score_seconds = 0, wait_seconds = 0;  // of the last call; the last two are of all cores together
    int steps = 0;
    std::atomic<int> written{0};  // tokens so far, for whoever watches

   private:
    struct Slot { int row = -1, at = 0; llama_token next = 0; int asks = -1; };
    enum State { kCpu, kNpu, kScore, kEnded };

    struct Group {
        explicit Group(const Fast& f) : slot(kRows), x(size_t(kRows) * f.size_), ends(x.size()), in(x.size()), out(x.size()), packed(kai_get_lhs_packed_size_lhs_quant_pack_qai8dxp_f32(kRows, f.size_, 4, 4, 1)) {}
        std::vector<Slot> slot;
        std::vector<float> x, ends;  // every row's numbers between the layers, and what the asking rows ended with
        std::vector<int16_t> in, out;
        std::vector<char> packed;
        std::unique_ptr<float16_t[]> memory;
        size_t memory_size = 0;
        State state = kEnded;
        int phase = 0, next = 0, total = 0, finished = 0, busy = 0, asking = 0;
        long order = 0;
        std::vector<int> asked;  // slots, in the order of `ends`
        std::vector<float> top;
        std::vector<llama_token> word;
    };

    // One weight in the layout Arm's function wants.
    struct Weight { std::vector<char> data; size_t rows = 0, width = 0; };

    struct Layer { std::vector<float> before, middle; Weight qkv, o; };

    struct Scratch {
        std::vector<float> a, qkv, t, o, scores;
        std::vector<char> packed;
    };

    Fast(Npu& npu, const llama_vocab* vocab, const std::vector<int>& cores) : npu_(npu), vocab_(vocab), cores_(cores) {}

    // ---------------------------------------------------------------- the model file

    bool floats(const std::string& name, std::vector<float>& out, int64_t from = 0, int64_t count = -1) {
        const int64_t id = gguf_find_tensor(info_, name.c_str());
        const ggml_tensor* t = id >= 0 ? ggml_get_tensor(names_, name.c_str()) : nullptr;
        if (t == nullptr) return false;
        const auto to_float = ggml_get_type_traits(t->type)->to_float;
        if (t->type != GGML_TYPE_F32 && !to_float) return false;
        if (count < 0) count = t->ne[1];
        const size_t bytes = ggml_row_size(t->type, t->ne[0]);
        std::vector<char> raw(bytes * count);
        if (fseeko(file_, off_t(gguf_get_data_offset(info_) + gguf_get_tensor_offset(info_, id) + bytes * from), SEEK_SET) != 0 || std::fread(raw.data(), 1, raw.size(), file_) != raw.size()) return false;
        out.resize(size_t(t->ne[0]) * count);
        for (int64_t r = 0; r < count; r++) {
            if (t->type == GGML_TYPE_F32) std::memcpy(&out[r * t->ne[0]], &raw[r * bytes], bytes);
            else to_float(&raw[r * bytes], &out[r * t->ne[0]], t->ne[0]);
        }
        return true;
    }

    // Eight bits a number, with one scale for each output, as Arm's code takes it.
    static Weight pack(const std::vector<float>& values, size_t rows, size_t width, const std::vector<float>& bias) {
        std::vector<int8_t> steps(rows * width);
        std::vector<float> scales(rows);
        for (size_t r = 0; r < rows; r++) {
            float top = 1e-9f;
            for (size_t c = 0; c < width; c++) top = std::max(top, std::fabs(values[r * width + c]));
            scales[r] = top / 127;
            for (size_t c = 0; c < width; c++) steps[r * width + c] = int8_t(std::lround(values[r * width + c] / scales[r]));
        }
        Weight w;
        w.rows = rows;
        w.width = width;
        w.data.resize(kai_get_rhs_packed_size_rhs_pack_nxk_qsi8cxp_qsi8cx_neon(rows, width, 4, 4, 1));
        const kai_rhs_pack_qsi8cx_params params{1, 1.0f};
        kai_run_rhs_pack_nxk_qsi8cxp_qsi8cx_neon(1, rows, width, 4, 4, 1, steps.data(), bias.empty() ? nullptr : bias.data(), scales.data(), w.data.data(), 0, &params);
        return w;
    }

    bool number(const char* name, double& out) const {
        const int64_t key = gguf_find_key(info_, name);
        if (key < 0) return false;
        const gguf_type type = gguf_get_kv_type(info_, key);
        if (type == GGUF_TYPE_UINT32) out = gguf_get_val_u32(info_, key);
        else if (type == GGUF_TYPE_FLOAT32) out = gguf_get_val_f32(info_, key);
        else return false;
        return true;
    }

    bool load(const char* path) {
        ggml_context* names = nullptr;
        const std::unique_ptr<gguf_context, decltype(&gguf_free)> info(gguf_init_from_file(path, {true, &names}), gguf_free);
        const std::unique_ptr<ggml_context, decltype(&ggml_free)> held(names, ggml_free);
        info_ = info.get();
        names_ = names;
        file_ = std::fopen(path, "rb");
        if (!info || !file_) return false;
        const int64_t kind = gguf_find_key(info_, "general.architecture");
        if (kind < 0 || std::strcmp(gguf_get_val_str(info_, kind), "qwen2") != 0) return false;
        double size, heads, kv_heads, layers, eps, base;
        if (!number("qwen2.embedding_length", size) || !number("qwen2.attention.head_count", heads) || !number("qwen2.attention.head_count_kv", kv_heads) ||
            !number("qwen2.block_count", layers) || !number("qwen2.attention.layer_norm_rms_epsilon", eps) || !number("qwen2.rope.freq_base", base)) return false;
        size_ = int(size);
        kv_heads_ = int(kv_heads);
        layers_ = int(layers);
        shared_ = int(heads / kv_heads);
        head_ = int(size / heads);
        eps_ = float(eps);
        base_ = base;
        // The attention below is written for heads of 64 numbers, seven of which share their keys and values.
        if (head_ != 64 || shared_ != 7 || size_ != head_ * shared_ * kv_heads_ || size_ % 8 != 0 || layers_ != npu_.layers()) return false;
        layer_.resize(layers_);
        const int half = kv_heads_ * head_;
        for (int n = 0; n < layers_; n++) {
            const std::string at = "blk." + std::to_string(n) + ".";
            std::vector<float> all, part, bias, some;
            for (const char* which : {"attn_q", "attn_k", "attn_v"}) {
                if (!floats(at + which + ".weight", part) || !floats(at + which + ".bias", some)) return false;
                all.insert(all.end(), part.begin(), part.end());
                bias.insert(bias.end(), some.begin(), some.end());
            }
            if (all.size() != size_t(size_) * (size_ + 2 * half) || bias.size() != size_t(size_ + 2 * half)) return false;
            layer_[n].qkv = pack(all, size_ + 2 * half, size_, bias);
            if (!floats(at + "attn_output.weight", part) || part.size() != size_t(size_) * size_) return false;
            layer_[n].o = pack(part, size_, size_, {});
            if (!floats(at + "attn_norm.weight", layer_[n].before) || !floats(at + "ffn_norm.weight", layer_[n].middle)) return false;
        }
        if (!floats("output_norm.weight", last_)) return false;

        const char* name = gguf_find_tensor(info_, "output.weight") >= 0 ? "output.weight" : "token_embd.weight";
        if (gguf_find_tensor(info_, "output.bias") >= 0) return false;
        for (const char* table : {name, "token_embd.weight"}) {
            const int64_t id = gguf_find_tensor(info_, table);
            const ggml_tensor* t = id >= 0 ? ggml_get_tensor(names_, table) : nullptr;
            if (t == nullptr || t->type != GGML_TYPE_Q8_0 || t->ne[0] != size_ || t->ne[1] != llama_vocab_n_tokens(vocab_)) return false;
            (table == name ? words_at_ : reads_at_) = gguf_get_data_offset(info_) + gguf_get_tensor_offset(info_, id);
            if (table == name && std::strcmp(name, "token_embd.weight") == 0) reads_at_ = words_at_;
        }
        words_ = Scorer::likely(vocab_);
        info_ = nullptr;
        names_ = nullptr;
        return (likely_ = table(words_)).rows == words_.size();
    }

    // Rows of the table of words, read as they are in the file (8 bits, a scale for every 32 numbers).
    std::vector<float> read_words(uint64_t start, const llama_token* words, size_t count) {
        const size_t bytes = ggml_row_size(GGML_TYPE_Q8_0, size_);
        std::vector<char> raw(bytes);
        std::vector<float> out(count * size_);
        for (size_t i = 0; i < count; i++) {
            if (pread(fileno(file_), raw.data(), bytes, off_t(start + bytes * words[i])) != ssize_t(bytes)) return {};
            ggml_get_type_traits(GGML_TYPE_Q8_0)->to_float(raw.data(), &out[i * size_], size_);
        }
        return out;
    }

    // In parts, because all of it as real numbers would take a few hundred megabytes for a moment.
    Weight table(const std::vector<llama_token>& words) {
        Weight all;
        all.width = size_;
        for (size_t from = 0; from < words.size(); from += 4096) {
            const size_t count = std::min<size_t>(4096, words.size() - from);
            const std::vector<float> part = read_words(words_at_, &words[from], count);
            if (part.empty()) return {};
            const Weight packed = pack(part, count, size_, {});
            all.data.insert(all.data.end(), packed.data.begin(), packed.data.end());
            all.rows += count;
        }
        return all;
    }

    // The less common words of the rows themselves.
    bool add_words(std::vector<llama_token> tokens) {
        std::sort(tokens.begin(), tokens.end());
        tokens.erase(std::unique(tokens.begin(), tokens.end()), tokens.end());
        tokens.erase(std::remove_if(tokens.begin(), tokens.end(), [this](llama_token t) { return std::binary_search(words_.begin(), words_.end(), t); }), tokens.end());
        extra_ = std::move(tokens);
        if (extra_.empty()) { rare_ = {}; return true; }
        rare_ = table(extra_);
        return rare_.rows == extra_.size();
    }

    // ---------------------------------------------------------------- arithmetic

    static void multiply(const char* packed, size_t rows, const Weight& w, size_t from, size_t count, float* out, size_t stride) {
        kai_run_matmul_clamp_f32_qai8dxp4x4_qsi8cxp4x4_16x4_neon_dotprod(rows, count, w.width, packed,
            w.data.data() + kai_get_rhs_packed_offset_matmul_clamp_f32_qai8dxp4x4_qsi8cxp4x4_16x4_neon_dotprod(from, w.width), out, stride * sizeof(float), sizeof(float), -3e38f, 3e38f);
    }

    void normalise(const float* in, const float* weight, float* out) const {
        float32x4_t a = vdupq_n_f32(0), b = a;
        for (int i = 0; i < size_; i += 8) {
            const float32x4_t p = vld1q_f32(in + i), q = vld1q_f32(in + i + 4);
            a = vfmaq_f32(a, p, p);
            b = vfmaq_f32(b, q, q);
        }
        const float scale = 1 / std::sqrt(vaddvq_f32(vaddq_f32(a, b)) / size_ + eps_);
        for (int i = 0; i < size_; i += 4) vst1q_f32(out + i, vmulq_n_f32(vmulq_f32(vld1q_f32(in + i), vld1q_f32(weight + i)), scale));
    }

    static float32x4_t exponent(float32x4_t x) {
        x = vmaxq_f32(x, vdupq_n_f32(-87));
        const float32x4_t n = vrndnq_f32(vmulq_n_f32(x, 1.44269504f));
        const float32x4_t r = vfmsq_n_f32(vfmsq_n_f32(x, n, 0.693359375f), n, -2.12194440e-4f);
        float32x4_t y = vfmaq_f32(vdupq_n_f32(8.3333337e-3f), r, vdupq_n_f32(1.3888889e-3f));
        for (float c : {4.1666668e-2f, 1.6666667e-1f, 0.5f, 1.f, 1.f}) y = vfmaq_f32(vdupq_n_f32(c), y, r);
        return vreinterpretq_f32_s32(vaddq_s32(vreinterpretq_s32_f32(y), vshlq_n_s32(vcvtq_s32_f32(n), 23)));
    }

    void make_turns() {
        if (int(turns_.size()) >= room_ * head_) return;
        turns_.resize(size_t(room_) * head_);
        for (int at = 0; at < room_; at++) {
            for (int i = 0; i < head_ / 2; i++) {
                const double angle = at * std::pow(base_, -2.0 * i / head_);
                turns_[at * head_ + i] = float(std::cos(angle));
                turns_[at * head_ + head_ / 2 + i] = float(std::sin(angle));
            }
        }
    }

    // Turns one head by its place in the row, and makes it small.
    void turn(const float* in, int at, float scale, float16_t* out) const {
        const float *c = &turns_[size_t(at) * head_], *s = c + 32;
        for (int i = 0; i < 32; i += 8) {
            float32x4_t p[2], q[2];
            for (int k = 0; k < 2; k++) {
                const float32x4_t x = vld1q_f32(in + i + 4 * k), y = vld1q_f32(in + 32 + i + 4 * k), cs = vld1q_f32(c + i + 4 * k), sn = vld1q_f32(s + i + 4 * k);
                p[k] = vmulq_n_f32(vfmsq_f32(vmulq_f32(x, cs), y, sn), scale);
                q[k] = vmulq_n_f32(vfmaq_f32(vmulq_f32(y, cs), x, sn), scale);
            }
            vst1q_f16(out + i, vcombine_f16(vcvt_f16_f32(p[0]), vcvt_f16_f32(p[1])));
            vst1q_f16(out + 32 + i, vcombine_f16(vcvt_f16_f32(q[0]), vcvt_f16_f32(q[1])));
        }
    }

    // One row looks back at its own words. `memory` holds, for each set of shared heads, the keys and then the values of all places:
    // keys in blocks of eight places (number, place), values place after place.
    void look_back(const float* qkv, float16_t* memory, int at, float* out, std::vector<float>& scores) const {
        const float *q = qkv, *k = qkv + size_, *v = k + kv_heads_ * 64;
        const int blocks = at / 8 + 1, places = blocks * 8;
        scores.resize(places);
        std::vector<float16_t>& share = half_;
        share.resize(size_t(places) * 7);
        for (int set = 0; set < kv_heads_; set++, k += 64, v += 64, q += 7 * 64, out += 7 * 64) {
            float16_t *keys = memory + size_t(set) * room_ * 128, *values = keys + size_t(room_) * 64;
            float16_t turned[64], asks[7][64];
            turn(k, at, 1, turned);
            float16_t* block = keys + size_t(at / 8) * 512;
            if (at % 8 == 0) std::memset(block, 0, 1024);
            for (int i = 0; i < 64; i++) block[i * 8 + at % 8] = turned[i];
            for (int i = 0; i < 64; i += 8) vst1q_f16(values + size_t(at) * 64 + i, vcombine_f16(vcvt_f16_f32(vld1q_f32(v + i)), vcvt_f16_f32(vld1q_f32(v + i + 4))));
            for (int h = 0; h < 7; h++) turn(q + h * 64, at, 0.125f, asks[h]);

            for (int b = 0; b < blocks; b++) {
                const float16_t* key = keys + size_t(b) * 512;
                float16x8_t sum[7];
                for (auto& s : sum) s = vdupq_n_f16(0);
                for (int i = 0; i < 64; i++) {
                    const float16x8_t line = vld1q_f16(key + i * 8);
                    for (int h = 0; h < 7; h++) sum[h] = vfmaq_n_f16(sum[h], line, asks[h][i]);
                }
                for (int h = 0; h < 7; h++) vst1q_f16(&share[size_t(h) * places + b * 8], sum[h]);
            }
            for (int h = 0; h < 7; h++) {
                float16_t* mine = &share[size_t(h) * places];
                for (int i = at + 1; i < places; i++) mine[i] = -65504;
                float16x8_t high = vdupq_n_f16(-65504);
                for (int i = 0; i < places; i += 8) high = vmaxq_f16(high, vld1q_f16(mine + i));
                const float32x4_t top = vdupq_n_f32(vmaxvq_f16(high));
                float32x4_t total = vdupq_n_f32(0);
                for (int i = 0; i < places; i += 4) {
                    const float32x4_t e = exponent(vsubq_f32(vcvt_f32_f16(vld1_f16(mine + i)), top));
                    vst1q_f32(&scores[i], e);
                    total = vaddq_f32(total, e);
                }
                const float scale = 1 / vaddvq_f32(total);
                for (int i = 0; i < places; i += 8) vst1q_f16(mine + i, vcombine_f16(vcvt_f16_f32(vmulq_n_f32(vld1q_f32(&scores[i]), scale)), vcvt_f16_f32(vmulq_n_f32(vld1q_f32(&scores[i + 4]), scale))));
                float16x8_t sum[8];
                for (auto& s : sum) s = vdupq_n_f16(0);
                for (int i = 0; i <= at; i++) {
                    const float16_t* value = values + size_t(i) * 64;
                    for (int c = 0; c < 8; c++) sum[c] = vfmaq_n_f16(sum[c], vld1q_f16(value + c * 8), mine[i]);
                }
                for (int c = 0; c < 8; c++) {
                    vst1q_f32(out + h * 64 + c * 8, vcvt_f32_f16(vget_low_f16(sum[c])));
                    vst1q_f32(out + h * 64 + c * 8 + 4, vcvt_f32_f16(vget_high_f16(sum[c])));
                }
            }
        }
    }

    float16_t* memory(Group& g, int layer, int slot) const {
        const size_t one = size_t(room_) * kv_heads_ * 128;
        return slot < 0 ? first_.data() + one * layer : g.memory.get() + one * (size_t(layer) * slots_ + slot);
    }

    // Everything the CPU does for some rows between two calls of the NPU. phase 0 starts from the words, phase `layers_` ends the step.
    // With `reading`, the rows are the words of the shared start, one after the other.
    void between(Group& g, int phase, int from, int to, Scratch& s, bool reading = false) {
        const int half = kv_heads_ * 64, wide = size_ + 2 * half, count = to - from;
        bool any = false;
        for (int r = from; r < to; r++) any = any || g.slot[r].row >= 0;
        if (!any) return;
        for (int r = from; r < to; r++) {
            float* x = &g.x[size_t(r) * size_];
            if (phase == 0) {
                if (g.slot[r].row < 0) { std::fill_n(x, size_, 0.f); continue; }
                const std::vector<float> word = read_word(g.slot[r].next);
                std::copy(word.begin(), word.end(), x);
            } else {
                Npu::add_steps(&g.out[size_t(r) * size_], x, size_, npu_.out_scale(phase - 1));
            }
            if (phase == layers_) {
                if (!reading && g.slot[r].asks >= 0) normalise(x, last_.data(), &g.ends[size_t(g.slot[r].asks) * size_]);
            }
        }
        if (phase == layers_) return;
        const Layer& layer = layer_[phase];
        s.a.resize(size_t(kChunk) * size_);
        s.qkv.resize(size_t(kChunk) * wide);
        s.t.resize(s.a.size());
        s.o.resize(s.a.size());
        s.packed.resize(kai_get_lhs_packed_size_lhs_quant_pack_qai8dxp_f32(kChunk, size_, 4, 4, 1));
        for (int i = 0; i < count; i++) normalise(&g.x[size_t(from + i) * size_], layer.before.data(), &s.a[size_t(i) * size_]);
        kai_run_lhs_quant_pack_qai8dxp_f32(count, size_, 4, 4, 1, 0, s.a.data(), size_ * sizeof(float), s.packed.data());
        multiply(s.packed.data(), count, layer.qkv, 0, wide, s.qkv.data(), wide);
        for (int i = 0; i < count; i++) {
            const Slot& slot = g.slot[from + i];
            float* t = &s.t[size_t(i) * size_];
            if (slot.row < 0) std::fill_n(t, size_, 0.f);
            else look_back(&s.qkv[size_t(i) * wide], memory(g, phase, reading ? -1 : from + i), slot.at, t, s.scores);
        }
        kai_run_lhs_quant_pack_qai8dxp_f32(count, size_, 4, 4, 1, 0, s.t.data(), size_ * sizeof(float), s.packed.data());
        multiply(s.packed.data(), count, layer.o, 0, size_, s.o.data(), size_);
        for (int i = 0; i < count; i++) {
            float *x = &g.x[size_t(from + i) * size_], *o = &s.o[size_t(i) * size_];
            for (int c = 0; c < size_; c += 4) vst1q_f32(x + c, vaddq_f32(vld1q_f32(x + c), vld1q_f32(o + c)));
            normalise(x, layer.middle.data(), &s.a[size_t(i) * size_]);
        }
        Npu::to_steps(s.a.data(), &g.in[size_t(from) * size_], size_t(count) * size_, 1 / npu_.in_scale(phase));
    }

    std::vector<float> read_word(llama_token word) { return read_words(reads_at_, &word, 1); }

    // The best of some words for every row that asks for one.
    void score(Group& g, int part, Scratch& s) {
        const bool rare = size_t(part) * kWords >= likely_.rows;
        const Weight& w = rare ? rare_ : likely_;
        const size_t from = size_t(part) * kWords - (rare ? parts(likely_) * kWords : 0), count = std::min<size_t>(kWords, w.rows - from);
        const std::vector<llama_token>& words = rare ? extra_ : words_;
        s.scores.resize(size_t(kRows) * kWords);
        multiply(g.packed.data(), g.asking, w, from, count, s.scores.data(), kWords);
        for (int i = 0; i < g.asking; i++) {
            const float* mine = &s.scores[size_t(i) * kWords];
            float32x4_t high = vdupq_n_f32(-3e38f);
            size_t c = 0;
            for (; c + 4 <= count; c += 4) high = vmaxq_f32(high, vld1q_f32(mine + c));
            float top = vmaxvq_f32(high);
            for (; c < count; c++) top = std::max(top, mine[c]);
            s.t.resize(std::max(s.t.size(), size_t(kRows)));
            s.t[i] = top;
        }
        // Which word it was matters only for the few parts that are better than what was found before.
        std::lock_guard<std::mutex> l(best_);
        for (int i = 0; i < g.asking; i++) {
            if (s.t[i] < g.top[i]) continue;
            const float* mine = &s.scores[size_t(i) * kWords];
            const llama_token word = words[from + (std::find(mine, mine + count, s.t[i]) - mine)];
            // On a tie the lower number wins, as it does when every word is scored.
            if (s.t[i] > g.top[i] || word < g.word[i]) { g.top[i] = s.t[i]; g.word[i] = word; }
        }
    }

    static size_t parts(const Weight& w) { return (w.rows + kWords - 1) / kWords; }

    // ---------------------------------------------------------------- who does what

    void fill(Group& g, int s) {
        Slot& slot = g.slot[s];
        slot.row = waiting_ < int(rows_->size()) ? waiting_++ : -1;
        if (slot.row < 0) return;
        for (int n = 0; same_ > 0 && n < layers_; n++) {
            const float16_t* from = memory(g, n, -1);
            float16_t* to = memory(g, n, s);
            for (int set = 0; set < kv_heads_; set++, from += size_t(room_) * 128, to += size_t(room_) * 128) {
                std::memcpy(to, from, size_t(same_ + 7) / 8 * 1024);
                std::memcpy(to + size_t(room_) * 64, from + size_t(room_) * 64, size_t(same_) * 128);
            }
        }
        slot.at = same_;
        slot.next = (*rows_)[slot.row].prompt[same_];
        g.busy++;
    }

    void begin(Group& g) {
        g.asked.clear();
        for (int s = 0; s < kRows; s++) {
            Slot& slot = g.slot[s];
            slot.asks = -1;
            if (slot.row < 0) continue;
            if (slot.at + 1 >= int((*rows_)[slot.row].prompt.size())) {
                slot.asks = int(g.asked.size());
                g.asked.push_back(s);
            }
        }
        g.asking = int(g.asked.size());
        g.phase = 0;
        cpu(g);
    }

    void cpu(Group& g) {
        g.state = kCpu;
        g.next = g.finished = 0;
        g.total = (slots_ + kChunk - 1) / kChunk;
        g.order = order_++;
    }

    // Called by the core that finished the last part, while it holds the lock.
    void advance(Group& g) {
        if (g.state == kCpu && g.phase < layers_) {
            g.state = kNpu;
            g.order = order_++;
            npu_wakes_.notify_one();
            return;
        }
        if (g.state == kCpu) {
            if (g.asking > 0) {
                kai_run_lhs_quant_pack_qai8dxp_f32(g.asking, size_, 4, 4, 1, 0, g.ends.data(), size_ * sizeof(float), g.packed.data());
                g.top.assign(g.asking, -3e38f);
                g.word.assign(g.asking, 0);
                g.state = kScore;
                g.next = g.finished = 0;
                g.total = int(parts(likely_) + parts(rare_));
                cores_wake_.notify_all();
                return;
            }
        }
        steps++;
        for (int s = 0; s < kRows; s++) {
            Slot& slot = g.slot[s];
            if (slot.row < 0) continue;
            Row& row = (*rows_)[slot.row];
            slot.at++;
            if (slot.asks < 0) { slot.next = row.prompt[slot.at]; continue; }
            slot.next = g.word[slot.asks];
            const bool end = llama_vocab_is_eog(vocab_, slot.next);
            if (!end) {
                char piece[256];
                const int length = llama_token_to_piece(vocab_, slot.next, piece, sizeof(piece), 0, false);
                if (length > 0) row.text.append(piece, length);
                row.tokens++;
                written.fetch_add(1, std::memory_order_relaxed);
            }
            if (end || row.tokens >= max_tokens_) {
                g.busy--;
                fill(g, s);
            }
        }
        if (g.busy > 0) begin(g);
        else {
            g.state = kEnded;
            if (--active_ == 0) npu_wakes_.notify_one();
        }
        cores_wake_.notify_all();
    }

    bool over() const { return active_ == 0 || failed_ || stop_->load(); }

    void work(int thread) {
        Scratch scratch;
        using clock = std::chrono::steady_clock;
        std::unique_lock<std::mutex> l(lock_);
        for (int done = 0;; done++) {
            // Android forgets which cores the threads chose whenever the app comes to the front or leaves it.
            if (done % 256 == 0) stay_on(cores_[thread]);
            Group* mine = nullptr;
            const auto asked = clock::now();
            while (true) {
                if (over()) { cores_wake_.notify_all(); npu_wakes_.notify_all(); return; }
                for (auto& g : groups_) {
                    if (!g || (g->state != kCpu && g->state != kScore) || g->next >= g->total) continue;
                    if (!mine || (g->state == kCpu && (mine->state != kCpu || g->order < mine->order))) mine = g.get();
                }
                if (mine) break;
                // Short, so that stop() is seen soon.
                cores_wake_.wait_for(l, std::chrono::milliseconds(50));
            }
            const auto start = clock::now();
            wait_seconds += std::chrono::duration<double>(start - asked).count();
            const int part = mine->next++, phase = mine->phase;
            const bool scoring = mine->state == kScore;
            l.unlock();
            if (scoring) score(*mine, part, scratch);
            else between(*mine, phase, part * kChunk, std::min((part + 1) * kChunk, slots_), scratch);
            l.lock();
            if (scoring) score_seconds += std::chrono::duration<double>(clock::now() - start).count();
            if (++mine->finished == mine->total) advance(*mine);
        }
    }

    // A thread that only keeps the NPU busy, on any core.
    void feed() {
        cpu_set_t any;
        CPU_ZERO(&any);
        for (int core = 0; core < 16; core++) CPU_SET(core, &any);
        sched_setaffinity(0, sizeof(any), &any);
        setpriority(PRIO_PROCESS, gettid(), -19);  // it works for microseconds, and everything else waits for it
        std::unique_lock<std::mutex> l(lock_);
        while (true) {
            Group* mine = nullptr;
            while (true) {
                if (over()) { cores_wake_.notify_all(); return; }
                for (auto& g : groups_) if (g && g->state == kNpu && (!mine || g->order < mine->order)) mine = g.get();
                if (mine) break;
                npu_wakes_.wait_for(l, std::chrono::milliseconds(50));
            }
            l.unlock();
            const auto start = std::chrono::steady_clock::now();
            const bool ok = npu_.compute(mine->phase, mine->in.data(), mine->out.data());
            l.lock();
            npu_seconds += std::chrono::duration<double>(std::chrono::steady_clock::now() - start).count();
            if (!ok) failed_ = true;
            mine->phase++;
            cpu(*mine);
            cores_wake_.notify_all();
        }
    }

    // The start that all rows share, one thread, up to kRows words at once.
    bool read_same() {
        Group& g = *groups_[0];
        Scratch scratch;
        for (int from = 0; from < same_; from += kRows) {
            const int count = std::min(kRows, same_ - from);
            for (int s = 0; s < kRows; s++) {
                g.slot[s].row = s < count ? 0 : -1;
                g.slot[s].at = from + s;
                g.slot[s].next = s < count ? (*rows_)[0].prompt[from + s] : 0;
                g.slot[s].asks = -1;
            }
            for (int phase = 0; phase < layers_; phase++) {
                if (stop_->load()) return false;
                for (int r = 0; r < count; r += kChunk) between(g, phase, r, std::min(r + kChunk, count), scratch, true);
                if (!npu_.compute(phase, g.in.data(), g.out.data())) { failed_ = true; return false; }
            }
        }
        return true;
    }

    static bool stay_on(int core) {
        if (core < 0) return false;
        cpu_set_t set;
        CPU_ZERO(&set);
        CPU_SET(core, &set);
        return sched_setaffinity(0, sizeof(set), &set) == 0;
    }

    Npu& npu_;
    const llama_vocab* vocab_;
    std::vector<int> cores_;
    std::FILE* file_ = nullptr;
    gguf_context* info_ = nullptr;
    ggml_context* names_ = nullptr;
    uint64_t words_at_ = 0, reads_at_ = 0;
    int size_ = 0, kv_heads_ = 0, layers_ = 0, shared_ = 0, head_ = 0;
    float eps_ = 0;
    double base_ = 0;
    std::vector<Layer> layer_;
    std::vector<float> last_, turns_;
    std::vector<llama_token> words_, extra_;
    Weight likely_, rare_;

    std::vector<Row>* rows_ = nullptr;
    const std::atomic<bool>* stop_ = nullptr;
    int max_tokens_ = 0, waiting_ = 0, same_ = 0, room_ = 0, slots_ = 0, active_ = 0;
    long order_ = 0;
    bool failed_ = false;
    mutable std::vector<float16_t> first_;
    std::vector<std::unique_ptr<Group>> groups_;
    std::mutex lock_, best_;
    std::condition_variable cores_wake_, npu_wakes_;
    static inline thread_local std::vector<float16_t> half_;
};
