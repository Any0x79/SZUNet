#include "szu.hpp"

#include <algorithm>
#include <atomic>
#include <csignal>
#include <future>
#include <iostream>
#include <stdexcept>
#include <thread>

namespace {
static_assert(std::atomic<bool>::is_always_lock_free, "The signal handler needs a lock-free stop flag");
std::atomic<bool> interrupted{false};
void on_interrupt(int) { interrupted.store(true, std::memory_order_relaxed); }
bool stopped() { return interrupted.load(std::memory_order_relaxed); }

bool pause(szu::Seconds duration) {
    using namespace std::chrono;
    const auto end = steady_clock::now() + duration;
    while (!stopped()) {
        const auto remaining = end - steady_clock::now();
        if (remaining <= steady_clock::duration::zero()) return true;
        std::this_thread::sleep_for(std::min(remaining, duration_cast<steady_clock::duration>(milliseconds{200})));
    }
    return false;
}
void usage() {
    std::cout << "szu-net 0.1.0\n"
                 "Usage: szu-net [--config PATH] [--profile teaching|dorm] [--interval SECONDS]\n"
                 "               [--once | --check | --set-password]\n"
                 "       szu-net --list-networks | --help | --version\n"
                 "Configuration default: ./config.ini\n"
                 "With profile=auto, submits both authentication flows in parallel once.\n"
                 "--interval overrides the single-profile monitoring interval (5-86400; default 180).\n"
                 "Choose --profile when storing a password in auto mode.\n"
                 "Exit: 0 accepted/online, 1 unsuccessful, 2 configuration or local error.\n";
}
enum class Mode { monitor, once, check, set_password, networks, help, version };

szu::Monitor make_monitor(const szu::Config& config, szu::Http& http) {
    return szu::Monitor(config, http, [&config] { return szu::match_network(config); },
                        [&config] { return szu::load_password(config); }, pause);
}

void print_state(szu::Profile profile, szu::State state) {
    std::cout << '[' << szu::profile_name(profile) << "] " << szu::state_message(state) << std::endl;
}

int monitor_profile(const szu::Config& config, szu::Http& http, Mode mode) {
    auto monitor = make_monitor(config, http);
    std::optional<szu::State> last;
    while (!stopped()) {
        const auto result = monitor.cycle(mode == Mode::check);
        if (result.state == szu::State::stopped) break;
        if (last != result.state) print_state(config.profile, result.state);
        last = result.state;
        if (mode != Mode::monitor) return result.success() ? 0 : 1;
        if (!pause(monitor.next_delay(result))) break;
    }
    return 0;
}

std::optional<szu::Network> authentication_network(const std::vector<szu::Config>& profiles) {
    for (const auto& network : szu::list_networks()) {
        if (std::any_of(profiles.begin(), profiles.end(), [&](const szu::Config& profile) {
                return network.id == profile.interface_id && network.gateway == profile.gateway;
            })) return network;
    }
    return std::nullopt;
}

int run_automatic(const std::vector<szu::Config>& profiles, szu::Http& http, bool check_only) {
    const auto network = check_only ? std::optional<szu::Network>{} : authentication_network(profiles);
    struct Outcome {
        std::optional<szu::Result> result;
        std::string error;
    };
    const auto run_one = [&](const szu::Config& config) -> Outcome {
        try {
            auto monitor = make_monitor(config, http);
            if (check_only) return {monitor.cycle(true), {}};
            if (network) return {monitor.authenticate(*network), {}};
            return {szu::Result{szu::State::no_network}, {}};
        } catch (const std::runtime_error& e) {
            return {std::nullopt, e.what()};
        }
    };
    auto teaching = std::async(std::launch::async, run_one, std::cref(profiles.front()));
    const auto dorm = run_one(profiles.back());
    const auto teaching_result = teaching.get();

    const auto report = [](szu::Profile profile, const Outcome& outcome) {
        if (!outcome.result) {
            std::cerr << "Error [" << szu::profile_name(profile) << "]: " << outcome.error << '\n';
            return 2;
        }
        if (outcome.result->state == szu::State::stopped) return 1;
        print_state(profile, outcome.result->state);
        return outcome.result->success() ? 0 : 1;
    };
    const auto teaching_status = report(profiles.front().profile, teaching_result);
    const auto dorm_status = report(profiles.back().profile, dorm);
    return (teaching_status == 2 || dorm_status == 2) ? 2 : std::min(teaching_status, dorm_status);
}

int run(const std::vector<std::filesystem::path>& args) {
    std::filesystem::path config("config.ini");
    bool has_config = false;
    std::optional<szu::Profile> profile_override;
    std::optional<szu::Seconds> interval_override;
    Mode mode = Mode::monitor;
    for (std::size_t i = 0; i < args.size(); ++i) {
        const auto& a = args[i];
        if (a == "--config" || a == "--profile" || a == "--interval") {
            if (++i == args.size() || args[i].empty() ||
                args[i].native().rfind(std::filesystem::path("--").native(), 0) == 0)
                throw std::runtime_error("Expected a value for " + a.u8string());
            const auto& value = args[i];
            if (a == "--config") {
                if (has_config) throw std::runtime_error("Specify --config only once");
                config = value;
                has_config = true;
            } else if (a == "--profile") {
                if (profile_override) throw std::runtime_error("Specify --profile only once");
                if (value == "teaching") profile_override = szu::Profile::teaching;
                else if (value == "dorm") profile_override = szu::Profile::dorm;
                else throw std::runtime_error("--profile must be teaching or dorm");
            } else {
                if (interval_override) throw std::runtime_error("Specify --interval only once");
                interval_override = szu::parse_interval(value.u8string());
            }
            continue;
        }
        if (mode != Mode::monitor) throw std::runtime_error("Choose only one mode; see --help");
        if (a == "--once") mode = Mode::once;
        else if (a == "--check") mode = Mode::check;
        else if (a == "--set-password") mode = Mode::set_password;
        else if (a == "--list-networks") mode = Mode::networks;
        else if (a == "--help" || a == "-h") mode = Mode::help;
        else if (a == "--version") mode = Mode::version;
        else throw std::runtime_error("Unknown argument; see --help");
    }
    if (mode == Mode::help || mode == Mode::version || mode == Mode::networks) {
        if (has_config || profile_override || interval_override)
            throw std::runtime_error("This mode does not take --config, --profile or --interval");
        if (mode == Mode::help) usage();
        else if (mode == Mode::version) std::cout << "0.1.0\n";
        else {
            szu::CurlHttp init;
            const auto networks = szu::list_networks();
            if (networks.empty()) std::cout << "No connected IPv4 interface with a gateway.\n";
            for (const auto& n : networks) {
                std::cout << "interface=" << n.id << "  gateway_ipv4=" << n.gateway << "  local_ipv4=" << n.local_ip;
                if (n.label != n.id) std::cout << "  name=" << n.label;
                std::cout << '\n';
            }
        }
        return 0;
    }
#ifdef _WIN32
    std::signal(SIGINT, on_interrupt);
    std::signal(SIGTERM, on_interrupt);
#else
    struct sigaction int_handler{};
    int_handler.sa_handler = on_interrupt;
    sigemptyset(&int_handler.sa_mask);
    sigaction(SIGINT, &int_handler, nullptr);
    sigaction(SIGTERM, &int_handler, nullptr);
#endif
    szu::CurlHttp http(stopped);
    const auto profiles = szu::read_config(config, profile_override, interval_override);
    if (mode == Mode::set_password) {
        if (profiles.size() != 1) throw std::runtime_error("Use --set-password with --profile teaching or dorm");
        auto password = szu::prompt_password();
        try { szu::store_password(profiles.front(), password); }
        catch (...) { szu::wipe(password); throw; }
        szu::wipe(password);
        std::cout << "Password stored for the selected profile.\n";
        return 0;
    }
    const auto result = profiles.size() == 1 ? monitor_profile(profiles.front(), http, mode)
                                             : run_automatic(profiles, http, mode == Mode::check);
    if (stopped()) std::cout << "Stopped.\n";
    return result;
}
}

#ifdef _WIN32
int wmain(int argc, wchar_t* argv[]) {
#else
int main(int argc, char* argv[]) {
#endif
    try {
        std::vector<std::filesystem::path> args;
        for (int i = 1; i < argc; ++i) args.emplace_back(argv[i]);
        return run(args);
    } catch (const std::filesystem::filesystem_error&) {
        std::cerr << "Error: local file operation failed.\n";
    } catch (const std::runtime_error& e) {
        std::cerr << "Error: " << e.what() << '\n';
    } catch (const std::exception&) {
        std::cerr << "Error: unexpected local failure.\n";
    }
    return 2;
}
