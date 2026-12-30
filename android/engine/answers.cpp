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
    const auto opening = std::chrono::steady_clock::now();
    Loaded* loaded = open_model(argv[1], std::getenv("EKIDO_SAVED"), false);
    if (loaded == nullptr) return 3;
    if (std::getenv("EKIDO_GROUPS")) groups = atoi(std::getenv("EKIDO_GROUPS"));
    if (argc > 3 && !strcmp(argv[3], "every")) loaded->scorer.reset();
    std::cerr << (loaded->scorer || loaded->fast ? "likely words" : "every word") << ": ";
    std::cerr << "opened in " << std::chrono::duration<double>(std::chrono::steady_clock::now() - opening).count() << " s, " << (loaded->npu ? (loaded->npu->restored ? "NPU (saved)" : "NPU") : loaded->fast ? "Fast CPU" : "CPU only") << "\n";
    std::vector<Row> rows;
    std::map<std::string, double> times;
    if (std::getenv("EKIDO_STEPS")) step_times = &times;
    const auto start = std::chrono::steady_clock::now();
    if (!run_rows(*loaded, prompts, atoi(argv[2]), rows)) return 4;
    const double spent = std::chrono::duration<double>(std::chrono::steady_clock::now() - start).count();
    int tokens = 0;
    std::vector<std::pair<double, std::string>> steps;
    for (auto& [name, seconds] : times) steps.emplace_back(-seconds, name);
    std::sort(steps.begin(), steps.end());
    for (size_t i = 0; i < steps.size() && i < 14; i++) std::cerr << "  " << -steps[i].first << " s " << steps[i].second << "\n";
    for (auto& row : rows) {
        tokens += row.tokens;
        for (size_t at; (at = row.text.find('\n')) != std::string::npos;) row.text.replace(at, 1, " | ");
        std::cout << row.text << "\n";
    }
    std::cerr << rows.size() << " rows, " << tokens << " tokens, " << spent << " s, " << tokens / spent << " tokens/s, " << rows.size() / spent * 3600 << " rows/h\n";
    return 0;
}
