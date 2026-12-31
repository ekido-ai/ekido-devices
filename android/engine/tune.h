// Finds how many threads and rows at once are fastest on this phone. No model in here, so it can be tested alone.

#pragma once

#include <fcntl.h>
#include <unistd.h>

#include <algorithm>
#include <chrono>
#include <cstdio>
#include <sstream>
#include <string>
#include <vector>

namespace tune {

struct Core {
    int id;
    long capacity, frequency;
};

// Android's rating says more than the clock: a slow kind of core can have a high one.
inline std::vector<Core> strongest() {
    std::vector<Core> cores;
    for (int cpu = 0; cpu < 16; cpu++) {
        const std::string base = "/sys/devices/system/cpu/cpu" + std::to_string(cpu);
        auto read = [&](const char* name) {
            long value = 0;
            if (FILE* file = std::fopen((base + name).c_str(), "r")) {
                if (std::fscanf(file, "%ld", &value) != 1) value = 0;
                std::fclose(file);
            }
            return value;
        };
        Core core{cpu, read("/cpu_capacity"), read("/cpufreq/cpuinfo_max_freq")};
        if (core.capacity || core.frequency) cores.push_back(core);
    }
    std::sort(cores.begin(), cores.end(), [](Core a, Core b) {
        if (a.capacity != b.capacity) return a.capacity > b.capacity;
        if (a.frequency != b.frequency) return a.frequency > b.frequency;
        return a.id < b.id;
    });
    return cores;
}

struct Setting {
    int threads, rows;
};

constexpr Setting kDefault{4, 16};
constexpr int kThreads[] = {2, 3, 4, 6, 8};
constexpr int kEngineVersion = 1;  // bump when the CPU engine changes
using Clock = std::chrono::steady_clock;
constexpr auto kLimit = std::chrono::seconds(60);

template <class Answers>
struct Trial {
    double speed = 0;  // zero if it failed
    Answers answers;
};

inline Setting baseline(int cores) {
    return {cores > 0 ? std::min(cores, kDefault.threads) : kDefault.threads, kDefault.rows};
}

template <class Measure, class Stop, class Now = decltype(&Clock::now)>
Setting search(int cores, Measure measure, Stop stop, bool& save, Now now = Clock::now) {
    const Setting initial = baseline(cores);
    save = false;
    const auto start = now();
    auto done = [&] { return stop() || now() - start >= kLimit; };
    if (cores < 2 || done()) return initial;
    Setting best = initial;
    const auto base = measure(best);
    if (done() || !(base.speed > 0)) return initial;
    double speed = base.speed;
    auto attempt = [&](Setting setting) {
        if (done()) return false;
        const auto trial = measure(setting);
        if (done()) return false;
        if (trial.speed > speed && trial.answers == base.answers) {
            best = setting;
            speed = trial.speed;
        }
        return true;
    };
    auto finish = [&] {
        save = !stop();
        // At least 5% faster, including exactly 105 against 100.
        return save && speed * 20 >= base.speed * 21 ? best : initial;
    };
    for (int threads : kThreads) {
        if (threads > cores || threads == initial.threads) continue;
        if (!attempt({threads, kDefault.rows})) return finish();
    }
    for (int rows : {8, 32}) {
        if (!attempt({best.threads, rows})) return finish();
    }
    return finish();
}

inline std::string line(const std::vector<Core>& cores, Setting setting) {
    std::ostringstream out;
    out << 1 << ' ' << kEngineVersion << ' ' << cores.size();
    for (Core core : cores) out << ' ' << core.id << ' ' << core.capacity << ' ' << core.frequency;
    out << ' ' << setting.threads << ' ' << setting.rows << '\n';
    return out.str();
}

inline bool read(const std::string& path, const std::vector<Core>& cores, Setting& setting) {
    FILE* file = std::fopen(path.c_str(), "rb");
    if (!file) return false;
    char buffer[1024];
    const size_t size = std::fread(buffer, 1, sizeof(buffer), file);
    const bool ok = std::feof(file) && !std::ferror(file);
    std::fclose(file);
    if (!ok) return false;
    // Match only complete lines we could have written. No sizes or indices come from the file.
    const std::string saved(buffer, size);
    for (int threads : kThreads) {
        if (threads > static_cast<int>(cores.size())) continue;
        for (int rows : {8, 16, 32}) {
            if (saved == line(cores, {threads, rows})) {
                setting = {threads, rows};
                return true;
            }
        }
    }
    return false;
}

inline void save(const std::string& path, const std::vector<Core>& cores, Setting setting) {
    const std::string temp = path + ".tmp", data = line(cores, setting);
    // Only this app may read or write it.
    const int saved = ::open(temp.c_str(), O_WRONLY | O_CREAT | O_TRUNC | O_CLOEXEC, 0600);
    FILE* file = saved < 0 ? nullptr : ::fdopen(saved, "wb");
    if (!file) {
        if (saved >= 0) {  // opened, but no stream could be made from it
            ::close(saved);
            std::remove(temp.c_str());
        }
        return;
    }
    const bool ok = std::fwrite(data.data(), 1, data.size(), file) == data.size();
    if (std::fclose(file) || !ok || std::rename(temp.c_str(), path.c_str())) std::remove(temp.c_str());
}

}  // namespace tune
