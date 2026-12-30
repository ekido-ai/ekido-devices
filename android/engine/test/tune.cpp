#include <cassert>
#include <fstream>

#include "../tune.h"

using tune::Setting;
using Trial = tune::Trial<std::string>;

static void check(Setting got, int threads, int rows) {
    assert(got.threads == threads && got.rows == rows);
}

static void search() {
    auto running = [] { return false; };
    bool save;
    int calls = 0;
    auto measure = [&](Setting s) -> Trial {
        if (calls++ == 0) check(s, 4, 16);
        if (s.rows != 16) assert(s.threads == 2);
        if (s.threads == 6 || s.rows == 8) return {200, "wrong"};
        if (s.rows == 32) return {130, "right"};
        return {s.threads == 2 ? 120.0 : 100.0, "right"};
    };
    check(tune::search(8, measure, running, save), 2, 32);
    assert(calls == 7 && save);
    for (double speed : {104.99, 105.0}) {
        auto close = [&](Setting s) -> Trial {
            assert(s.threads <= 4);
            return {s.threads == 3 ? speed : 100, "same"};
        };
        check(tune::search(4, close, running, save), speed < 105 ? 4 : 3, 16);
    }
    check(tune::search(4, [](Setting s) -> Trial {
        if (s.threads != 2) return {100, "same"};
        return {s.rows == 8 ? 110.0 : 103.0, "same"};
    }, running, save), 2, 8);
    calls = 0;
    check(tune::search(8, [&](Setting) -> Trial {
        calls++;
        return {};
    }, running, save), 4, 16);
    assert(calls == 1 && !save);
    calls = 0;
    check(tune::search(8, measure, [&] { return calls == 3; }, save), 4, 16);
    assert(calls == 3 && !save);
    calls = 0;
    auto now = [&] { return std::chrono::seconds(calls * 20); };
    auto timed = [&](Setting s) -> Trial {
        const int threads[] = {4, 2, 3};
        assert(calls < 3);
        check(s, threads[calls], 16);
        return {100.0 + 10 * calls++, "same"};
    };
    check(tune::search(8, timed, running, save, now), 2, 16);
    assert(calls == 3 && save);  // the fastest trial ran out of time
    calls = 0;
    check(tune::search(8, measure, running, save, [&] { return std::chrono::seconds(calls * 60); }), 4, 16);
    assert(calls == 1 && !save);
    calls = 0;
    check(tune::search(8, measure, [] { return true; }, save), 4, 16);
    assert(!save);
    check(tune::search(0, measure, running, save), 4, 16);
    assert(calls == 0);
    check(tune::search(2, [](Setting s) -> Trial {
        assert(s.threads == 2);
        return {s.rows == 8 ? 120.0 : 100.0, "same"};
    }, running, save), 2, 8);
}

static void files() {
    const std::string path = "test-tune.setting";
    std::vector<tune::Core> cores{{2, 800, 2000}, {1, 700, 1800}, {0, 400, 1200}};
    Setting got{};
    tune::save(path, cores, {2, 32});
    assert(tune::read(path, cores, got));
    check(got, 2, 32);
    cores[0].capacity++;
    assert(!tune::read(path, cores, got));
    cores[0].capacity--;
    auto broken = [&](const std::string& data) {
        std::ofstream(path, std::ios::binary) << data;
        assert(!tune::read(path, cores, got));
    };
    const auto good = tune::line(cores, {2, 32});
    broken("garbage");
    broken(good.substr(0, good.size() - 1));
    broken(good + "extra");
    broken("9" + good.substr(1));
    broken("1 99" + good.substr(good.find(' ', 2)));
    broken(tune::line(cores, {4, 16}));
    broken(tune::line(cores, {2, 99}));
    broken(std::string(10000, '1'));
    std::remove(path.c_str());
    assert(!tune::read(path, cores, got));
}

int main() {
    search();
    files();
}
