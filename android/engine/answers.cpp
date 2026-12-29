// Runs the app's own engine code outside the app: answers <model.gguf> <max words> [every | <common words>] < prompts (one per line, "\n" written as \\n)
// With "every" it scores every word, as a comparison.
// Prints one answer per line, and the time on stderr. For comparing models and settings on a phone.
#include <chrono>
#include <iostream>

#include "engine.cpp"

int main(int argc, char** argv) {
    if (argc < 3) return 2;
    std::vector<std::string> prompts;
    for (std::string line; std::getline(std::cin, line);) {
        for (size_t at; (at = line.find("\\n")) != std::string::npos;) line.replace(at, 2, "\n");
        prompts.push_back(line);
    }
    llama_log_set([](ggml_log_level, const char*, void*) {}, nullptr);
    llama_backend_init();
    if (argc > 3 && atoi(argv[3]) > 0) Scorer::common = atoi(argv[3]);
    Loaded* loaded = open_model(argv[1]);
    if (loaded == nullptr) return 3;
    if (argc > 3 && !strcmp(argv[3], "every")) loaded->scorer.reset();
    std::cerr << (loaded->scorer ? "likely words" : "every word") << ": ";
    std::vector<Row> rows;
    const auto start = std::chrono::steady_clock::now();
    if (!run_rows(*loaded, prompts, atoi(argv[2]), rows)) return 4;
    const double spent = std::chrono::duration<double>(std::chrono::steady_clock::now() - start).count();
    int tokens = 0;
    for (auto& row : rows) {
        tokens += row.tokens;
        for (size_t at; (at = row.text.find('\n')) != std::string::npos;) row.text.replace(at, 1, " | ");
        std::cout << row.text << "\n";
    }
    std::cerr << rows.size() << " rows, " << tokens << " tokens, " << spent << " s, " << tokens / spent << " tokens/s, " << rows.size() / spent * 3600 << " rows/h\n";
    return 0;
}
