#include "szu.hpp"

#include <algorithm>
#include <csignal>
#include <iostream>
#include <stdexcept>
#include <thread>

namespace {
volatile std::sig_atomic_t interrupted = 0;
void on_interrupt(int) { interrupted = 1; }
bool stopped() { return interrupted != 0; }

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
                 "Usage: szu-net [--config PATH] [--once | --check | --set-password]\n"
                 "       szu-net --list-networks | --help | --version\n"
                 "Without a mode, runs continuously. Configuration default: ./config.ini\n"
                 "Exit: 0 online/success, 1 offline/not verified, 2 configuration or local error.\n";
}
enum class Mode { monitor, once, check, set_password, networks, help, version };
int run(const std::vector<std::filesystem::path>& args) {
    std::filesystem::path config("config.ini");
    bool has_config = false;
    Mode mode = Mode::monitor;
    for (std::size_t i = 0; i < args.size(); ++i) {
        const auto& a = args[i];
        if (a == "--config") {
            if (has_config || ++i == args.size() || args[i].empty() ||
                args[i].native().rfind(std::filesystem::path("--").native(), 0) == 0)
                throw std::runtime_error("Expected one --config PATH");
            config = args[i];
            has_config = true;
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
        if (has_config) throw std::runtime_error("This mode does not take --config");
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
    const auto c = szu::read_config(config);
    if (mode == Mode::set_password) {
        auto password = szu::prompt_password();
        try { szu::store_password(c, password); }
        catch (...) { szu::wipe(password); throw; }
        szu::wipe(password);
        std::cout << "Password stored for the selected profile.\n";
        return 0;
    }
    szu::Monitor monitor(c, http, [&] { return szu::match_network(c); },
                         [&] { return szu::load_password(c); }, pause);
    std::optional<szu::State> last;
    while (!stopped()) {
        const auto result = monitor.cycle(mode == Mode::check);
        if (result.state == szu::State::stopped) break;
        if (!last || *last != result.state)
            std::cout << '[' << szu::profile_name(c.profile) << "] " << szu::state_message(result.state) << std::endl;
        last = result.state;
        if (mode != Mode::monitor) return result.success() ? 0 : 1;
        if (!pause(monitor.next_delay(result))) break;
    }
    std::cout << "Stopped.\n";
    return 0;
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
