// Runs the big block of every layer on a MediaTek NPU.
//
// In our model that block (three large multiplications a layer) is about 87% of all the work. The weights are 8-bit with one
// scale per row, and the numbers in between are 16-bit: with 8-bit numbers in between, a test on the laptop kept the same next
// word only 48% of the time, and with 16-bit ones 96%. The NPU always takes kRows words at once; missing ones are zeros.
//
// The phone's own library is opened at run time. When it isn't there, or refuses anything, open() returns null and the CPU does
// all the work. The model file carries seven numbers a layer ("ekido.npu.ranges"): the largest value seen at each step inside the block.

#pragma once

#include <android/NeuralNetworksTypes.h>
#include <arm_neon.h>
#include <dlfcn.h>
#include <sched.h>
#include <sys/resource.h>
#include <unistd.h>

#include <algorithm>
#include <atomic>
#include <chrono>
#include <cmath>
#include <condition_variable>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <deque>
#include <memory>
#include <mutex>
#include <string>
#include <thread>
#include <vector>

#include "ggml.h"
#include "gguf.h"

class Npu {
   public:
    static constexpr int kRows = 128;

    static std::unique_ptr<Npu> open(const char* model, const char* saved) {
        std::unique_ptr<Npu> made(new Npu());
        return made->load(model, saved) ? std::move(made) : nullptr;
    }

    ~Npu() {
        if (feeder_.joinable()) {
            { std::lock_guard<std::mutex> l(jobs_lock_); closing_ = true; }
            jobs_changed_.notify_all();
            feeder_.join();
        }
        for (auto& block : blocks_) {
            if (block.plan) f_.compilation_free(block.plan);
            if (block.model) f_.model_free(block.model);
        }
        if (library_) dlclose(library_);
    }

    // Groups of rows take turns: one has the CPU while another has the NPU. Whoever computes on the CPU holds `cpu`, so the
    // helper threads of two groups never fight over the same cores.
    static constexpr int kLanes = 2;
    std::mutex cpu;

    // One block for `rows` words. Called for every layer, by the thread that holds `cpu`, so nothing here allocates.
    bool run(int lane, int layer, const float* in, float* out, int rows) {
        std::vector<int16_t>&in_ = lanes_[lane].in, &out_ = lanes_[lane].out;
        Block& block = blocks_[layer];
        for (int from = 0; from < rows; from += kRows) {
            const int now = std::min(kRows, rows - from);
            to_steps(in + size_t(from) * size_, in_.data(), size_t(now) * size_, 1 / block.in);
            if (now < kRows) std::fill(in_.begin() + size_t(now) * size_, in_.end(), int16_t{0});
            const auto asked = std::chrono::steady_clock::now();
            cpu.unlock();
            const bool ok = feed(lane, block);
            const auto end = std::chrono::steady_clock::now();
            cpu.lock();
            waited_npu += std::chrono::duration<double>(end - asked).count();
            waited_cpu += std::chrono::duration<double>(std::chrono::steady_clock::now() - end).count();
            if (!ok) return false;
            from_steps(out_.data(), out + size_t(from) * size_, size_t(now) * size_, block.out);
        }
        return true;
    }

    // For the engine's graph: thread 0 waits for the NPU, and the others sleep meanwhile instead of keeping their cores hot.
    static void step(ggml_tensor* out, const ggml_tensor* in, int thread, int, void* what) {
        const int lane = int(reinterpret_cast<intptr_t>(what) >> 16), layer = int(reinterpret_cast<intptr_t>(what) & 0xffff);
        std::atomic<uint32_t>& finished = current->lanes_[lane].finished;
        thread_local uint32_t calls = 0;
        calls++;
        if (thread == 0) {
            if (!current->run(lane, layer, static_cast<const float*>(in->data), static_cast<float*>(out->data), int(ggml_nrows(in)))) current->failed = true;
            finished.fetch_add(1, std::memory_order_release);
            finished.notify_all();
            return;
        }
        for (uint32_t seen = finished.load(std::memory_order_acquire); int32_t(seen - calls) < 0; seen = finished.load(std::memory_order_acquire)) finished.wait(seen);
    }

    static inline Npu* current = nullptr;
    std::atomic<bool> failed{false};
    double seconds = 0, waited_npu = 0, waited_cpu = 0;  // of all groups together
    bool restored = false;

   private:
    struct Type { int32_t type; uint32_t count; const uint32_t* dims; float scale; int32_t zero; };
    struct Scales { uint32_t dim, count; const float* values; };
    struct Block { void* model = nullptr; void* plan = nullptr; float in = 0, out = 0; };

    struct {
        int (*model_create)(void**);
        void (*model_free)(void*);
        int (*model_finish)(void*);
        int (*model_operand)(void*, const Type*);
        int (*model_value)(void*, int32_t, const void*, size_t);
        int (*model_scales)(void*, int32_t, const Scales*);
        int (*model_operation)(void*, int, uint32_t, const uint32_t*, uint32_t, const uint32_t*);
        int (*model_ends)(void*, uint32_t, const uint32_t*, uint32_t, const uint32_t*);
        int (*model_restore)(void**, void**, const void*, size_t);
        int (*compilation_create)(void*, void**);
        void (*compilation_free)(void*);
        int (*compilation_finish)(void*);
        int (*compilation_prefer)(void*, int32_t);
        int (*compilation_size)(void*, size_t*);
        int (*compilation_store)(void*, void*, size_t);
        int (*execution_create)(void*, void**);
        void (*execution_free)(void*);
        int (*execution_input)(void*, int32_t, const Type*, const void*, size_t);
        int (*execution_output)(void*, int32_t, const Type*, void*, size_t);
        int (*execution_compute)(void*);
        int (*execution_boost)(void*, uint8_t);
    } f_{};

    Npu() = default;

    bool functions() {
        library_ = dlopen("libneuronusdk_adapter.mtk.so", RTLD_NOW);
        if (!library_) return false;
        bool all = true;
        auto get = [&](auto& to, const char* name, bool needed = true) {
            to = reinterpret_cast<std::decay_t<decltype(to)>>(dlsym(library_, name));
            if (needed && !to) all = false;
        };
        get(f_.model_create, "NeuronModel_create"); get(f_.model_free, "NeuronModel_free"); get(f_.model_finish, "NeuronModel_finish");
        get(f_.model_operand, "NeuronModel_addOperand"); get(f_.model_value, "NeuronModel_setOperandValue");
        get(f_.model_scales, "NeuronModel_setOperandSymmPerChannelQuantParams"); get(f_.model_operation, "NeuronModel_addOperation");
        get(f_.model_ends, "NeuronModel_identifyInputsAndOutputs"); get(f_.model_restore, "NeuronModel_restoreFromCompiledNetwork", false);
        get(f_.compilation_create, "NeuronCompilation_create"); get(f_.compilation_free, "NeuronCompilation_free");
        get(f_.compilation_finish, "NeuronCompilation_finish"); get(f_.compilation_prefer, "NeuronCompilation_setPreference");
        get(f_.compilation_size, "NeuronCompilation_getCompiledNetworkSize", false); get(f_.compilation_store, "NeuronCompilation_storeCompiledNetwork", false);
        get(f_.execution_create, "NeuronExecution_create"); get(f_.execution_free, "NeuronExecution_free");
        get(f_.execution_input, "NeuronExecution_setInput"); get(f_.execution_output, "NeuronExecution_setOutput"); get(f_.execution_compute, "NeuronExecution_compute");
        get(f_.execution_boost, "NeuronExecution_setBoostHint", false);
        return all;
    }

    // Hands one block to the feeder and sleeps until it is done.
    bool feed(int lane, const Block& block) {
        std::unique_lock<std::mutex> l(jobs_lock_);
        lanes_[lane].block = &block;
        jobs_changed_.notify_all();
        jobs_changed_.wait(l, [&] { return lanes_[lane].block == nullptr; });
        return lanes_[lane].ok;
    }

    // A thread that only keeps the NPU busy. It may run on any core: the groups' own threads share one core, so when one of them
    // was computing, the other could not start the NPU and it stood still almost half the time.
    void feeder() {
        cpu_set_t any;
        CPU_ZERO(&any);
        for (int core = 0; core < 16; core++) CPU_SET(core, &any);
        sched_setaffinity(0, sizeof(any), &any);
        setpriority(PRIO_PROCESS, gettid(), -19);  // it works for microseconds, and everything else waits for it
        std::unique_lock<std::mutex> l(jobs_lock_);
        for (int turn = 0;;) {
            jobs_changed_.wait(l, [&] { return closing_ || std::any_of(lanes_, lanes_ + kLanes, [](const Lane& x) { return x.block != nullptr; }); });
            if (closing_) return;
            while (lanes_[turn].block == nullptr) turn = (turn + 1) % kLanes;
            Lane& lane = lanes_[turn];
            turn = (turn + 1) % kLanes;
            const Block& block = *lane.block;
            l.unlock();
            const auto start = std::chrono::steady_clock::now();
            // A new call each time: a kept one went on answering for the numbers it was first given.
            void* run = nullptr;
            const size_t bytes = lane.in.size() * 2;
            bool ok = f_.execution_create(block.plan, &run) == 0;
            if (ok && f_.execution_boost) f_.execution_boost(run, 100);
            ok = ok && f_.execution_input(run, 0, nullptr, lane.in.data(), bytes) == 0 && f_.execution_output(run, 0, nullptr, lane.out.data(), bytes) == 0 && f_.execution_compute(run) == 0;
            if (run) f_.execution_free(run);
            seconds += std::chrono::duration<double>(std::chrono::steady_clock::now() - start).count();
            l.lock();
            lane.ok = ok;
            lane.block = nullptr;
            jobs_changed_.notify_all();
        }
    }

    static void to_steps(const float* in, int16_t* out, size_t n, float scale) {
        size_t i = 0;
        const float32x4_t s = vdupq_n_f32(scale);
        for (; i + 8 <= n; i += 8) {
            const int16x4_t a = vqmovn_s32(vcvtnq_s32_f32(vmulq_f32(vld1q_f32(in + i), s))), b = vqmovn_s32(vcvtnq_s32_f32(vmulq_f32(vld1q_f32(in + i + 4), s)));
            vst1q_s16(out + i, vmaxq_s16(vcombine_s16(a, b), vdupq_n_s16(-32767)));
        }
        for (; i < n; i++) out[i] = int16_t(std::clamp(std::lround(in[i] * scale), -32767L, 32767L));
    }

    static void from_steps(const int16_t* in, float* out, size_t n, float scale) {
        size_t i = 0;
        for (; i + 8 <= n; i += 8) {
            const int16x8_t v = vld1q_s16(in + i);
            vst1q_f32(out + i, vmulq_n_f32(vcvtq_f32_s32(vmovl_s16(vget_low_s16(v))), scale));
            vst1q_f32(out + i + 4, vmulq_n_f32(vcvtq_f32_s32(vmovl_s16(vget_high_s16(v))), scale));
        }
        for (; i < n; i++) out[i] = in[i] * scale;
    }

    // A weight as 8-bit numbers with one scale per output row.
    struct Weight { std::vector<int8_t> values; std::vector<float> scales; uint32_t from = 0, to = 0; };

    static bool read(std::FILE* file, const gguf_context* info, ggml_context* names, const std::string& name, Weight& w) {
        const int64_t id = gguf_find_tensor(info, name.c_str());
        const ggml_tensor* t = id >= 0 ? ggml_get_tensor(names, name.c_str()) : nullptr;
        if (t == nullptr) return false;
        w.from = uint32_t(t->ne[0]);
        w.to = uint32_t(t->ne[1]);
        const auto to_float = ggml_get_type_traits(t->type)->to_float;
        const size_t bytes = ggml_row_size(t->type, t->ne[0]);
        std::vector<char> row(bytes);
        std::vector<float> real(w.from);
        w.values.resize(size_t(w.from) * w.to);
        w.scales.resize(w.to);
        if (fseeko(file, off_t(gguf_get_data_offset(info) + gguf_get_tensor_offset(info, id)), SEEK_SET) != 0) return false;
        for (uint32_t r = 0; r < w.to; r++) {
            if (std::fread(row.data(), 1, bytes, file) != bytes) return false;
            if (t->type == GGML_TYPE_F32) std::copy_n(reinterpret_cast<const float*>(row.data()), w.from, real.data());
            else if (to_float) to_float(row.data(), real.data(), w.from);
            else return false;
            float top = 1e-9f;
            for (float v : real) top = std::max(top, std::fabs(v));
            w.scales[r] = top / 127;
            for (uint32_t c = 0; c < w.from; c++) w.values[size_t(r) * w.from + c] = int8_t(std::lround(real[c] / w.scales[r]));
        }
        return true;
    }

    bool build(Block& block, const Weight& gate, const Weight& up, const Weight& down, const float* range) {
        static const int32_t none = 0, one = 1;
        std::deque<std::vector<uint32_t>> dims;
        std::deque<std::vector<int32_t>> zeros;
        uint32_t next = 0;
        bool ok = f_.model_create(&block.model) == 0;
        auto add = [&](int type, std::vector<uint32_t> d, float scale) {
            dims.push_back(std::move(d));
            const Type t{type, uint32_t(dims.back().size()), dims.back().data(), scale, 0};
            ok = ok && f_.model_operand(block.model, &t) == 0;
            return next++;
        };
        auto number = [&](const int32_t* v) { const uint32_t i = add(ANEURALNETWORKS_INT32, {}, 0); ok = ok && f_.model_value(block.model, int32_t(i), v, 4) == 0; return i; };
        const uint32_t zero = number(&none), single = number(&one);
        auto middle = [&](uint32_t width, float scale) { return add(ANEURALNETWORKS_TENSOR_QUANT16_SYMM, {1, 8, kRows / 8, width}, scale); };
        auto operation = [&](int kind, std::vector<uint32_t> in, uint32_t out) { ok = ok && f_.model_operation(block.model, kind, uint32_t(in.size()), in.data(), 1, &out) == 0; return out; };
        auto multiply = [&](uint32_t in, const Weight& w, float scale) {
            const uint32_t weight = add(ANEURALNETWORKS_TENSOR_QUANT8_SYMM_PER_CHANNEL, {w.to, 1, 1, w.from}, 0);
            const Scales s{0, w.to, w.scales.data()};
            ok = ok && f_.model_scales(block.model, int32_t(weight), &s) == 0 && f_.model_value(block.model, int32_t(weight), w.values.data(), w.values.size()) == 0;
            zeros.emplace_back(w.to);
            const uint32_t bias = add(ANEURALNETWORKS_TENSOR_INT32, {w.to}, 0);
            ok = ok && f_.model_value(block.model, int32_t(bias), zeros.back().data(), w.to * 4) == 0;
            return operation(ANEURALNETWORKS_CONV_2D, {in, weight, bias, zero, zero, zero, zero, single, single, zero}, middle(w.to, scale));
        };
        float s[7];
        for (int i = 0; i < 7; i++) s[i] = range[i] / 32767;
        const uint32_t in = middle(gate.from, s[0]), g = multiply(in, gate, s[1]), u = multiply(in, up, s[2]);
        const uint32_t open = operation(ANEURALNETWORKS_LOGISTIC, {g}, middle(gate.to, 1.f / 32768));
        const uint32_t act = operation(ANEURALNETWORKS_MUL, {g, open, zero}, middle(gate.to, s[4]));
        const uint32_t out = multiply(operation(ANEURALNETWORKS_MUL, {act, u, zero}, middle(gate.to, s[5])), down, s[6]);
        ok = ok && f_.model_ends(block.model, 1, &in, 1, &out) == 0 && f_.model_finish(block.model) == 0;
        ok = ok && f_.compilation_create(block.model, &block.plan) == 0;
        if (ok) f_.compilation_prefer(block.plan, 1);  // the fastest single answer
        return ok && f_.compilation_finish(block.plan) == 0;
    }

    bool load(const char* model, const char* saved) {
        if (!functions()) return false;
        ggml_context* names = nullptr;
        gguf_context* info = gguf_init_from_file(model, {true, &names});
        if (info == nullptr) return false;
        std::FILE* file = std::fopen(model, "rb");
        const int64_t key = gguf_find_key(info, "ekido.npu.ranges");
        const bool has = key >= 0 && gguf_get_kv_type(info, key) == GGUF_TYPE_ARRAY && gguf_get_arr_type(info, key) == GGUF_TYPE_FLOAT32;
        const auto* numbers = has ? static_cast<const float*>(gguf_get_arr_data(info, key)) : nullptr;
        const size_t given = has ? gguf_get_arr_n(info, key) : 0;
        bool ok = file != nullptr && has;
        for (int n = 0; ok; n++) {
            const std::string name = "blk." + std::to_string(n) + ".ffn_";
            if (gguf_find_tensor(info, (name + "gate.weight").c_str()) < 0) break;
            const float* range = numbers + n * 7;
            ok = size_t(n + 1) * 7 <= given && std::all_of(range, range + 7, [](float v) { return std::isfinite(v) && v > 0; });
            if (!ok) break;
            size_ = size_t(ggml_get_tensor(names, (name + "gate.weight").c_str())->ne[0]);
            Block block;
            block.in = range[0] / 32767;
            block.out = range[6] / 32767;
            const std::string kept = saved ? std::string(saved) + "." + std::to_string(n) : "";
            if (ok && !(saved && restore(kept, block))) {
                Weight gate, up, down;
                ok = read(file, info, names, name + "gate.weight", gate) && read(file, info, names, name + "up.weight", up) && read(file, info, names, name + "down.weight", down) &&
                     build(block, gate, up, down, range);
                if (ok && saved) store(kept, block);
            }
            blocks_.push_back(block);
        }
        if (file) std::fclose(file);
        gguf_free(info);
        ggml_free(names);
        for (Lane& lane : lanes_) {
            lane.in.resize(size_ * kRows);
            lane.out.resize(size_ * kRows);
        }
        if (!ok || blocks_.empty()) return false;
        feeder_ = std::thread([this] { feeder(); });
        return true;
    }

    bool restore(const std::string& path, Block& block) {
        std::FILE* file = f_.model_restore ? std::fopen(path.c_str(), "rb") : nullptr;
        if (!file) return false;
        fseeko(file, 0, SEEK_END);
        std::vector<char> data(size_t(ftello(file)));
        fseeko(file, 0, SEEK_SET);
        bool ok = !data.empty() && std::fread(data.data(), 1, data.size(), file) == data.size();
        std::fclose(file);
        ok = ok && f_.model_restore(&block.model, &block.plan, data.data(), data.size()) == 0;
        if (!ok) block.model = block.plan = nullptr;
        restored = restored || ok;
        return ok;
    }

    void store(const std::string& path, Block& block) {
        size_t size = 0;
        if (!f_.compilation_size || !f_.compilation_store || f_.compilation_size(block.plan, &size) != 0 || size == 0) return;
        std::vector<char> data(size);
        if (f_.compilation_store(block.plan, data.data(), size) != 0) return;
        const std::string part = path + ".part";
        if (std::FILE* file = std::fopen(part.c_str(), "wb")) {
            const bool ok = std::fwrite(data.data(), 1, size, file) == size;
            if (std::fclose(file) == 0 && ok) std::rename(part.c_str(), path.c_str());
        }
    }

    void* library_ = nullptr;
    std::vector<Block> blocks_;
    size_t size_ = 0;
    struct Lane {
        std::vector<int16_t> in, out;
        std::atomic<uint32_t> finished{0};
        const Block* block = nullptr;  // what the NPU has to do for this group
        bool ok = false;
    } lanes_[kLanes];
    std::mutex jobs_lock_;
    std::condition_variable jobs_changed_;
    bool closing_ = false;
    std::thread feeder_;
};
