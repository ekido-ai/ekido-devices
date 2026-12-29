// Stands in for the phone's NPU library (libneuronusdk_adapter.mtk.so) on an ordinary ARM machine, so that the engine can be tested
// without a phone. It knows only the three operations npu.h uses, and calculates them with the same 8-bit weights and 16-bit numbers
// in between. It says nothing about speed, and the real NPU may round the last bit differently.

#include <algorithm>
#include <cmath>
#include <cstdint>
#include <cstring>
#include <map>
#include <vector>

#include "android/NeuralNetworksTypes.h"

namespace {
struct Type { int32_t type; uint32_t count; const uint32_t* dims; float scale; int32_t zero; };
struct Scales { uint32_t dim, count; const float* values; };
struct Operand { int type; std::vector<uint32_t> dims; float scale; std::vector<char> value; std::vector<float> scales; };
struct Operation { int kind; std::vector<uint32_t> in; uint32_t out; };
struct Model { std::vector<Operand> operands; std::vector<Operation> operations; uint32_t in = 0, out = 0; bool finished = false; };
struct Run { const Model* model; const int16_t* in = nullptr; int16_t* out = nullptr; size_t in_bytes = 0, out_bytes = 0; };

Model* model(void* m) { return static_cast<Model*>(m); }
Run* run(void* r) { return static_cast<Run*>(r); }
size_t size(const Operand& o) { size_t n = 1; for (uint32_t d : o.dims) n *= d; return n; }
int16_t round16(float v) { return int16_t(std::clamp(std::nearbyint(v), -32768.f, 32767.f)); }

void multiply(const Operand& in, const int16_t* x, const Operand& weight, const Operand& out, int16_t* y) {
    const size_t from = weight.dims[3], to = weight.dims[0], rows = size(in) / from;
    const auto* w = reinterpret_cast<const int8_t*>(weight.value.data());
    #pragma omp parallel for num_threads(4)
    for (size_t c = 0; c < to; c++) {
        const float scale = in.scale * weight.scales[c] / out.scale;
        for (size_t r = 0; r < rows; r++) {
            int64_t total = 0;
            // 256 products of 16 and 8 bits fit in 32 bits.
            for (size_t i = 0; i < from; i += 256) {
                int32_t part = 0;
                for (size_t k = i, end = std::min(from, i + 256); k < end; k++) part += int32_t(x[r * from + k]) * w[c * from + k];
                total += part;
            }
            y[r * to + c] = round16(float(double(total) * scale));
        }
    }
}
}  // namespace

extern "C" {
int NeuronModel_create(void** m) { *m = new Model(); return 0; }
void NeuronModel_free(void* m) { delete model(m); }
int NeuronModel_finish(void* m) { model(m)->finished = true; return 0; }
int NeuronModel_addOperand(void* m, const Type* t) {
    model(m)->operands.push_back({t->type, std::vector<uint32_t>(t->dims, t->dims + t->count), t->scale, {}, {}});
    return 0;
}
int NeuronModel_setOperandValue(void* m, int32_t i, const void* value, size_t bytes) {
    const char* from = static_cast<const char*>(value);
    model(m)->operands.at(i).value.assign(from, from + bytes);
    return 0;
}
int NeuronModel_setOperandSymmPerChannelQuantParams(void* m, int32_t i, const Scales* s) {
    if (s->dim != 0) return 1;
    model(m)->operands.at(i).scales.assign(s->values, s->values + s->count);
    return 0;
}
int NeuronModel_addOperation(void* m, int kind, uint32_t ins, const uint32_t* in, uint32_t outs, const uint32_t* out) {
    if (outs != 1 || (kind != ANEURALNETWORKS_CONV_2D && kind != ANEURALNETWORKS_LOGISTIC && kind != ANEURALNETWORKS_MUL)) return 1;
    model(m)->operations.push_back({kind, std::vector<uint32_t>(in, in + ins), *out});
    return 0;
}
int NeuronModel_identifyInputsAndOutputs(void* m, uint32_t ins, const uint32_t* in, uint32_t outs, const uint32_t* out) {
    if (ins != 1 || outs != 1) return 1;
    model(m)->in = *in;
    model(m)->out = *out;
    return 0;
}
int NeuronCompilation_create(void* m, void** c) { *c = m; return model(m)->finished ? 0 : 1; }
void NeuronCompilation_free(void*) {}
int NeuronCompilation_finish(void*) { return 0; }
int NeuronCompilation_setPreference(void*, int32_t) { return 0; }
int NeuronExecution_create(void* c, void** r) { *r = new Run{model(c)}; return 0; }
void NeuronExecution_free(void* r) { delete run(r); }
int NeuronExecution_setInput(void* r, int32_t, const Type*, const void* data, size_t bytes) { run(r)->in = static_cast<const int16_t*>(data); run(r)->in_bytes = bytes; return 0; }
int NeuronExecution_setOutput(void* r, int32_t, const Type*, void* data, size_t bytes) { run(r)->out = static_cast<int16_t*>(data); run(r)->out_bytes = bytes; return 0; }
int NeuronExecution_compute(void* r) {
    const Run& job = *run(r);
    const Model& m = *job.model;
    if (job.in_bytes != size(m.operands[m.in]) * 2 || job.out_bytes != size(m.operands[m.out]) * 2) return 1;
    std::map<uint32_t, std::vector<int16_t>> made;
    auto values = [&](uint32_t i) { return i == m.in ? job.in : made.at(i).data(); };
    for (const Operation& op : m.operations) {
        const Operand &a = m.operands[op.in[0]], &out = m.operands[op.out];
        const int16_t* x = values(op.in[0]);
        std::vector<int16_t> y(size(out));
        if (op.kind == ANEURALNETWORKS_CONV_2D) {
            multiply(a, x, m.operands[op.in[1]], out, y.data());
        } else if (op.kind == ANEURALNETWORKS_LOGISTIC) {
            for (size_t i = 0; i < y.size(); i++) y[i] = round16(1 / (1 + std::exp(-x[i] * a.scale)) / out.scale);
        } else {
            const int16_t* z = values(op.in[1]);
            const float scale = a.scale * m.operands[op.in[1]].scale / out.scale;
            for (size_t i = 0; i < y.size(); i++) y[i] = round16(float(x[i]) * float(z[i]) * scale);
        }
        made[op.out] = std::move(y);
    }
    std::memcpy(job.out, made.at(m.out).data(), job.out_bytes);
    return 0;
}
}
