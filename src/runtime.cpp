#include "szu.hpp"

#include <algorithm>
#include <future>
#include <stdexcept>
#include <thread>

namespace szu {
namespace {
Monitor make_monitor(const Config& config, Http& http, const Pause& pause) {
    return Monitor(config, http, [&config] { return match_network(config); },
                   [&config] { return load_password(config); }, pause);
}

int run_single(const Config& config, Http& http, RunMode mode, const std::function<bool()>& stopped,
               const Pause& pause, const StatusReport& report) {
    auto monitor = make_monitor(config, http, pause);
    std::optional<State> last;
    while (!stopped()) {
        const auto result = monitor.cycle(mode == RunMode::check);
        if (result.state == State::stopped) break;
        if (last != result.state) report(config.profile, state_message(result.state), false);
        last = result.state;
        if (mode != RunMode::monitor) return result.success() ? 0 : 1;
        if (!pause(monitor.next_delay(result))) break;
    }
    return 0;
}

std::optional<Network> authentication_network(const std::vector<Config>& profiles) {
    for (const auto& network : list_networks()) {
        if (std::any_of(profiles.begin(), profiles.end(), [&](const Config& profile) {
                return network.id == profile.interface_id && network.gateway == profile.gateway;
            })) return network;
    }
    return std::nullopt;
}

int run_automatic(const std::vector<Config>& profiles, Http& http, bool check_only,
                  const Pause& pause, const StatusReport& report) {
    const auto network = check_only ? std::optional<Network>{} : authentication_network(profiles);
    struct Outcome {
        std::optional<Result> result;
        std::string error;
    };
    const auto run_one = [&](const Config& config) -> Outcome {
        try {
            auto monitor = make_monitor(config, http, pause);
            if (check_only) return {monitor.cycle(true), {}};
            if (network) return {monitor.authenticate(*network), {}};
            return {Result{State::no_network}, {}};
        } catch (const std::runtime_error& e) {
            return {std::nullopt, e.what()};
        }
    };
    auto teaching = std::async(std::launch::async, run_one, std::cref(profiles.front()));
    const auto dorm = run_one(profiles.back());
    const auto teaching_result = teaching.get();

    const auto report_outcome = [&](Profile profile, const Outcome& outcome) {
        if (!outcome.result) {
            report(profile, outcome.error, true);
            return 2;
        }
        if (outcome.result->state == State::stopped) return 1;
        report(profile, state_message(outcome.result->state), false);
        return outcome.result->success() ? 0 : 1;
    };
    const auto teaching_status = report_outcome(profiles.front().profile, teaching_result);
    const auto dorm_status = report_outcome(profiles.back().profile, dorm);
    return (teaching_status == 2 || dorm_status == 2) ? 2 : std::min(teaching_status, dorm_status);
}
}

int run_profiles(const std::vector<Config>& profiles, Http& http, RunMode mode,
                 const std::function<bool()>& stopped, const StatusReport& report) {
    if (stopped()) return 0;
    const Pause pause = [&](Seconds duration) {
        using namespace std::chrono;
        const auto end = steady_clock::now() + duration;
        while (!stopped()) {
            const auto remaining = end - steady_clock::now();
            if (remaining <= steady_clock::duration::zero()) return true;
            std::this_thread::sleep_for(std::min(remaining, duration_cast<steady_clock::duration>(milliseconds(200))));
        }
        return false;
    };
    if (profiles.size() == 1) return run_single(profiles.front(), http, mode, stopped, pause, report);
    return run_automatic(profiles, http, mode == RunMode::check, pause, report);
}
} // namespace szu
