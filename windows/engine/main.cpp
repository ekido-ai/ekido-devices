// Standalone greedy inference helper for Ekido for Windows bulk runs.
// Uses the exact same llama.cpp commit pinned in android/engine/CMakeLists.txt.
//
// Protocol (stdin -> stdout, one JSON object per line):
//   Request:  {"model_path":"...","max_tokens":128,"rows":[{"index":0,"prompt":"..."}]}
//   Response: {"answers":[{"index":0,"text":"...","tokens":12}]}
// Errors go to stderr and exit non-zero. Never prints customer prompts to logs.

#include <algorithm>
#include <cctype>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <iostream>
#include <limits>
#include <sstream>
#include <stdexcept>
#include <string>
#include <thread>
#include <vector>

#include "llama.h"

namespace {

struct RowInput {
    uint32_t index = 0;
    std::string prompt;
};

struct Request {
    std::string model_path;
    uint32_t max_tokens = 128;
    std::vector<RowInput> rows;
};

struct AnswerOutput {
    uint32_t index = 0;
    std::string text;
    uint32_t tokens = 0;
};

class JsonParser {
public:
    explicit JsonParser(const std::string& input) : s_(input) {}

    void skip_ws() {
        while (pos_ < s_.size() && std::isspace(static_cast<unsigned char>(s_[pos_]))) {
            pos_++;
        }
    }

    char peek() {
        skip_ws();
        if (pos_ >= s_.size()) {
            throw std::runtime_error("unexpected end of JSON");
        }
        return s_[pos_];
    }

    void expect(char ch) {
        if (peek() != ch) {
            throw std::runtime_error(std::string("expected '") + ch + "'");
        }
        pos_++;
    }

    bool eat(char ch) {
        if (peek() == ch) {
            pos_++;
            return true;
        }
        return false;
    }

    static void append_utf8(std::string& out, uint32_t cp) {
        if (cp <= 0x7F) {
            out.push_back(static_cast<char>(cp));
        } else if (cp <= 0x7FF) {
            out.push_back(static_cast<char>(0xC0 | ((cp >> 6) & 0x1F)));
            out.push_back(static_cast<char>(0x80 | (cp & 0x3F)));
        } else if (cp <= 0xFFFF) {
            out.push_back(static_cast<char>(0xE0 | ((cp >> 12) & 0x0F)));
            out.push_back(static_cast<char>(0x80 | ((cp >> 6) & 0x3F)));
            out.push_back(static_cast<char>(0x80 | (cp & 0x3F)));
        } else if (cp <= 0x10FFFF) {
            out.push_back(static_cast<char>(0xF0 | ((cp >> 18) & 0x07)));
            out.push_back(static_cast<char>(0x80 | ((cp >> 12) & 0x3F)));
            out.push_back(static_cast<char>(0x80 | ((cp >> 6) & 0x3F)));
            out.push_back(static_cast<char>(0x80 | (cp & 0x3F)));
        }
    }

    uint32_t parse_hex4() {
        if (pos_ + 4 > s_.size()) {
            throw std::runtime_error("truncated unicode escape");
        }
        uint32_t val = 0;
        for (int i = 0; i < 4; i++) {
            char c = s_[pos_++];
            val <<= 4;
            if (c >= '0' && c <= '9') {
                val |= static_cast<uint32_t>(c - '0');
            } else if (c >= 'a' && c <= 'f') {
                val |= static_cast<uint32_t>(10 + c - 'a');
            } else if (c >= 'A' && c <= 'F') {
                val |= static_cast<uint32_t>(10 + c - 'A');
            } else {
                throw std::runtime_error("invalid unicode escape");
            }
        }
        return val;
    }

    std::string parse_string() {
        expect('"');
        std::string out;
        while (pos_ < s_.size()) {
            char c = s_[pos_++];
            if (c == '"') {
                return out;
            }
            if (c == '\\') {
                if (pos_ >= s_.size()) {
                    throw std::runtime_error("truncated escape");
                }
                char esc = s_[pos_++];
                switch (esc) {
                    case '"': out.push_back('"'); break;
                    case '\\': out.push_back('\\'); break;
                    case '/': out.push_back('/'); break;
                    case 'b': out.push_back('\b'); break;
                    case 'f': out.push_back('\f'); break;
                    case 'n': out.push_back('\n'); break;
                    case 'r': out.push_back('\r'); break;
                    case 't': out.push_back('\t'); break;
                    case 'u': {
                        uint32_t cp = parse_hex4();
                        if (cp >= 0xD800 && cp <= 0xDBFF) {
                            if (pos_ + 2 <= s_.size() && s_[pos_] == '\\' && s_[pos_ + 1] == 'u') {
                                pos_ += 2;
                                uint32_t low = parse_hex4();
                                if (low >= 0xDC00 && low <= 0xDFFF) {
                                    cp = 0x10000 + (((cp - 0xD800) << 10) | (low - 0xDC00));
                                }
                            }
                        }
                        append_utf8(out, cp);
                        break;
                    }
                    default:
                        throw std::runtime_error("unknown escape sequence");
                }
            } else {
                out.push_back(c);
            }
        }
        throw std::runtime_error("unterminated string");
    }

    uint32_t parse_u32() {
        skip_ws();
        size_t start = pos_;
        while (pos_ < s_.size() && std::isdigit(static_cast<unsigned char>(s_[pos_]))) {
            pos_++;
        }
        if (pos_ == start) {
            throw std::runtime_error("expected unsigned integer");
        }
        unsigned long long v = std::stoull(s_.substr(start, pos_ - start));
        if (v > std::numeric_limits<uint32_t>::max()) {
            throw std::runtime_error("integer overflow");
        }
        return static_cast<uint32_t>(v);
    }

    void skip_value() {
        char c = peek();
        if (c == '"') {
            (void)parse_string();
        } else if (c == '{') {
            pos_++;
            if (peek() == '}') {
                pos_++;
                return;
            }
            for (;;) {
                (void)parse_string();
                expect(':');
                skip_value();
                if (peek() == ',') {
                    pos_++;
                    continue;
                }
                expect('}');
                return;
            }
        } else if (c == '[') {
            pos_++;
            if (peek() == ']') {
                pos_++;
                return;
            }
            for (;;) {
                skip_value();
                if (peek() == ',') {
                    pos_++;
                    continue;
                }
                expect(']');
                return;
            }
        } else {
            while (pos_ < s_.size() && s_[pos_] != ',' && s_[pos_] != '}' && s_[pos_] != ']' &&
                   !std::isspace(static_cast<unsigned char>(s_[pos_]))) {
                pos_++;
            }
        }
    }

private:
    const std::string& s_;
    size_t pos_ = 0;
};

Request parse_request(const std::string& line) {
    JsonParser p(line);
    Request req;
    p.expect('{');
    if (p.peek() == '}') {
        throw std::runtime_error("empty request");
    }
    for (;;) {
        std::string key = p.parse_string();
        p.expect(':');
        if (key == "model_path") {
            req.model_path = p.parse_string();
        } else if (key == "max_tokens") {
            req.max_tokens = p.parse_u32();
        } else if (key == "rows") {
            p.expect('[');
            if (p.peek() != ']') {
                for (;;) {
                    RowInput row;
                    p.expect('{');
                    if (p.peek() != '}') {
                        for (;;) {
                            std::string rk = p.parse_string();
                            p.expect(':');
                            if (rk == "index") {
                                row.index = p.parse_u32();
                            } else if (rk == "prompt") {
                                row.prompt = p.parse_string();
                            } else {
                                p.skip_value();
                            }
                            if (p.eat(',')) {
                                continue;
                            }
                            p.expect('}');
                            break;
                        }
                    } else {
                        p.expect('}');
                    }
                    req.rows.push_back(std::move(row));
                    if (p.eat(',')) {
                        continue;
                    }
                    p.expect(']');
                    break;
                }
            } else {
                p.expect(']');
            }
        } else {
            p.skip_value();
        }
        if (p.eat(',')) {
            continue;
        }
        p.expect('}');
        break;
    }
    return req;
}

std::string escape_json(const std::string& s) {
    std::string out;
    out.reserve(s.size() + 8);
    for (unsigned char c : s) {
        switch (c) {
            case '"': out += "\\\""; break;
            case '\\': out += "\\\\"; break;
            case '\b': out += "\\b"; break;
            case '\f': out += "\\f"; break;
            case '\n': out += "\\n"; break;
            case '\r': out += "\\r"; break;
            case '\t': out += "\\t"; break;
            default:
                if (c < 0x20) {
                    char buf[8];
                    std::snprintf(buf, sizeof(buf), "\\u%04x", c);
                    out += buf;
                } else {
                    out.push_back(static_cast<char>(c));
                }
        }
    }
    return out;
}

void write_batch_add(llama_batch& batch, llama_token tok, llama_pos pos, bool logits) {
    int32_t i = batch.n_tokens++;
    batch.token[i] = tok;
    batch.pos[i] = pos;
    batch.n_seq_id[i] = 1;
    batch.seq_id[i][0] = 0;
    batch.logits[i] = logits ? 1 : 0;
}

AnswerOutput answer_row(
    llama_context* ctx,
    const llama_vocab* vocab,
    const RowInput& row,
    uint32_t max_tokens
) {
    AnswerOutput out;
    out.index = row.index;
    if (max_tokens == 0) {
        return out;
    }

    int32_t n_prompt = -llama_tokenize(
        vocab,
        row.prompt.c_str(),
        static_cast<int32_t>(row.prompt.size()),
        nullptr,
        0,
        true,
        true
    );
    if (n_prompt <= 0) {
        return out;
    }
    std::vector<llama_token> prompt_tokens(static_cast<size_t>(n_prompt));
    if (llama_tokenize(
            vocab,
            row.prompt.c_str(),
            static_cast<int32_t>(row.prompt.size()),
            prompt_tokens.data(),
            n_prompt,
            true,
            true
        ) < 0) {
        throw std::runtime_error("tokenization failed");
    }

    llama_memory_clear(llama_get_memory(ctx), true);
    int32_t n_ctx = static_cast<int32_t>(llama_n_ctx(ctx));
    if (n_prompt >= n_ctx) {
        n_prompt = std::max(1, n_ctx - static_cast<int32_t>(max_tokens) - 1);
        prompt_tokens.resize(static_cast<size_t>(n_prompt));
    }

    llama_batch batch = llama_batch_init(std::max(n_prompt, 1), 0, 1);
    for (int32_t i = 0; i < n_prompt; i++) {
        write_batch_add(batch, prompt_tokens[static_cast<size_t>(i)], i, i == n_prompt - 1);
    }
    if (llama_decode(ctx, batch) != 0) {
        llama_batch_free(batch);
        throw std::runtime_error("prompt decode failed");
    }

    llama_sampler* sampler = llama_sampler_init_greedy();
    llama_pos pos = n_prompt;
    for (uint32_t step = 0; step < max_tokens && pos < n_ctx; step++) {
        llama_token next = llama_sampler_sample(sampler, ctx, -1);
        if (llama_vocab_is_eog(vocab, next)) {
            break;
        }
        char piece[256];
        int32_t n = llama_token_to_piece(vocab, next, piece, sizeof(piece), 0, false);
        if (n > 0) {
            out.text.append(piece, static_cast<size_t>(n));
        }
        out.tokens++;
        batch.n_tokens = 0;
        write_batch_add(batch, next, pos++, true);
        if (llama_decode(ctx, batch) != 0) {
            break;
        }
    }

    llama_sampler_free(sampler);
    llama_batch_free(batch);
    return out;
}

}  // namespace

int main() {
    std::string line;
    if (!std::getline(std::cin, line) || line.empty()) {
        std::cerr << "no request on stdin\n";
        return 2;
    }

    Request req;
    try {
        req = parse_request(line);
    } catch (const std::exception& e) {
        std::cerr << "bad request: " << e.what() << "\n";
        return 2;
    }
    if (req.model_path.empty()) {
        std::cerr << "missing model_path\n";
        return 2;
    }

    llama_log_set([](enum ggml_log_level, const char*, void*) {}, nullptr);
    llama_backend_init();

    llama_model_params mparams = llama_model_default_params();
    llama_model* model = llama_model_load_from_file(req.model_path.c_str(), mparams);
    if (model == nullptr) {
        std::cerr << "failed to load model\n";
        llama_backend_free();
        return 3;
    }

    uint32_t threads = std::max(1u, std::min(8u, std::thread::hardware_concurrency()));
    llama_context_params cparams = llama_context_default_params();
    cparams.n_ctx = 4096;
    cparams.n_batch = 512;
    cparams.n_threads = static_cast<int32_t>(threads);
    cparams.n_threads_batch = static_cast<int32_t>(threads);

    llama_context* ctx = llama_init_from_model(model, cparams);
    if (ctx == nullptr) {
        std::cerr << "failed to create context\n";
        llama_model_free(model);
        llama_backend_free();
        return 3;
    }

    const llama_vocab* vocab = llama_model_get_vocab(model);
    std::cout << "{\"answers\":[";
    try {
        for (size_t i = 0; i < req.rows.size(); i++) {
            AnswerOutput ans = answer_row(ctx, vocab, req.rows[i], req.max_tokens);
            if (i > 0) {
                std::cout << ",";
            }
            std::cout << "{\"index\":" << ans.index
                      << ",\"text\":\"" << escape_json(ans.text)
                      << "\",\"tokens\":" << ans.tokens << "}";
        }
    } catch (const std::exception& e) {
        std::cerr << "inference error: " << e.what() << "\n";
        llama_free(ctx);
        llama_model_free(model);
        llama_backend_free();
        return 4;
    }
    std::cout << "]}\n";
    std::cout.flush();

    llama_free(ctx);
    llama_model_free(model);
    llama_backend_free();
    return 0;
}
