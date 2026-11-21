#include "szu.hpp"

#include <chrono>
#include <deque>
#include <fstream>
#include <iostream>
#include <map>
#include <stdexcept>

#ifndef _WIN32
#include <cstdlib>
#include <sys/stat.h>
#endif

using namespace szu;
namespace {
const Network campus{"campus-test", "Test", "10.20.30.40", "10.20.30.1", 1};
const std::string base = "https://net.szu.edu.cn/cgi-bin/";
const std::string status = base + "rad_user_info";
const std::string challenge = base + "get_challenge";
const std::string login = base + "srun_portal";
const std::string token = "0123456789abcdef0123456789abcdef";
const std::string fake_password = "p&测试+\"";
const std::string fake_user = "student@example.test";
const Reply signed_in{200, "_({\"error\":\"ok\"})", {}};
const Reply signed_out{200, "_({\"error\":\"not_online_error\"});", {}};
const Reply challenge_ok{200, "_({\"challenge\":\"" + token + "\",\"client_ip\":\"10.20.30.40\"})", {}};
const Reply online{200, "Microsoft Connect Test\r\n", {}};
const Reply bad_probe{200, "<html>Sign in</html>", {}};
const Reply tls_failure{0, {}, {}, TransportError::tls};
const Reply outage{0, {}, {}, TransportError::network};

void check(bool predicate, const char* description) {
    if (!predicate) throw std::runtime_error(description);
}
struct Call {
    std::string url;
    Params params;
    bool sensitive;
};
struct Script final : Http {
    std::deque<std::pair<std::string, Reply>> script;
    std::vector<Call> calls;
    bool can_connect = true;
    int dialled = 0;
    Reply get(const Network& n, const std::string& url, const Params& p, bool sensitive) override {
        check(n.id == campus.id && n.gateway == campus.gateway, "monitor switched networks");
        check(!script.empty() && script.front().first == url, "unexpected HTTP request");
        calls.push_back({url, p, sensitive});
        auto r = script.front().second;
        script.pop_front();
        return r;
    }
    bool reachable(const Network& n, const std::string& url) override {
        check(n.id == campus.id && !url.empty(), "unexpected test reachability destination");
        ++dialled;
        return can_connect;
    }
};
struct Fixture {
    Config c;
    Script http;
    std::vector<int> waits;
    bool connected = true, have_password = true, keep_going = true;
    unsigned password_reads = 0;
    explicit Fixture(Profile profile = Profile::teaching) {
        c.profile = profile;
        c.username = fake_user;
        c.interface_id = campus.id;
        c.gateway = campus.gateway;
    }
    Monitor monitor() {
        return Monitor(c, http, [&]() -> std::optional<Network> {
            return connected ? std::optional<Network>(campus) : std::nullopt;
        }, [&]() -> std::optional<std::string> {
            ++password_reads;
            return have_password ? std::optional<std::string>(fake_password) : std::nullopt;
        }, [&](Seconds s) { waits.push_back(static_cast<int>(s.count())); return keep_going; });
    }
    void state(Monitor& m, State expected, bool check_only = false) {
        check(m.cycle(check_only).state == expected, "unexpected monitor state");
        check(http.script.empty(), "script contains unused responses");
    }
    Reply captive() const { return {302, {}, c.dorm_portal}; }
};

struct Temporary {
    std::filesystem::path path;
    Temporary() {
        for (unsigned i = 0; i < 30; ++i) {
            auto suffix = std::to_string(std::chrono::steady_clock::now().time_since_epoch().count());
            path = std::filesystem::temp_directory_path() / ("szu-net-test-" + suffix);
            if (std::filesystem::create_directory(path)) return;
        }
        throw std::runtime_error("Cannot allocate test directory");
    }
    ~Temporary() { std::error_code ec; std::filesystem::remove_all(path, ec); }
};
void config() {
    Temporary temp;
    auto ini = temp.path / "fixture.ini";
    const auto write = [&](const std::string& content) {
        std::ofstream stream(ini, std::ios::binary | std::ios::trunc);
        stream << content;
        check(stream.good(), "could not write temporary INI");
    };
    const std::string valid = "\xef\xbb\xbf; fixture\r\n[general]\r\nprofile=dorm\r\ninterval_seconds=5\r\n"
        "[dorm]\r\nusername=test@operator\r\ninterface=campus-test\r\ngateway_ipv4=10.20.30.1\r\n";
    write(valid);
    const auto single = read_config(ini);
    check(single.size() == 1, "single-profile INI selected more than one profile");
    const auto& c = single.front();
    check(c.profile == Profile::dorm && c.interval == Seconds{5} && !c.allow_http &&
          c.username == "test@operator" && c.gateway == "10.20.30.1", "INI defaults or UTF-8 BOM/CRLF");
    for (const auto suffix : {"allow_insecure_http=yes", "portal_url=http://8.8.8.8/login",
                               "portal_url=https://user@localhost/login", "portal_url=http://10.0.0.2/login?",
                               "username=duplicate", "password=never-commit"}) {
        write(valid + suffix);
        bool rejected = false;
        try { (void)read_config(ini); } catch (const std::runtime_error&) { rejected = true; }
        check(rejected, "invalid INI not rejected");
    }
    write(valid + "password=\nallow_insecure_http=true\n[probe]\nurl=https://probe.example.test/204\n"
                  "expected_status=204\nexpected_body=\n");
    const auto custom = read_config(ini).front();
    check(custom.allow_http && custom.probe_status == 204 && custom.probe_body.empty(), "custom probe/HTTP opt-in");

    write("[general]\nprofile=auto\n[teaching]\nusername=teacher-test\ninterface=teaching-test\n"
          "gateway_ipv4=10.11.12.1\n[dorm]\nusername=dorm-test\ninterface=dorm-test\ngateway_ipv4=10.21.22.1\n");
    const auto both = read_config(ini);
    check(both.size() == 2 && both[0].profile == Profile::teaching && both[1].profile == Profile::dorm &&
          both[0].username == "teacher-test" && both[1].username == "dorm-test" &&
          both[0].interface_id == "teaching-test" && both[1].interface_id == "dorm-test" &&
          both[0].gateway == "10.11.12.1" && both[1].gateway == "10.21.22.1" &&
          both[0].interval == Seconds{180} && both[1].interval == Seconds{180}, "automatic profile configuration");
    const auto overridden = read_config(ini, {}, parse_interval("7"));
    check(overridden.size() == 2 && overridden[0].interval == Seconds{7} && overridden[1].interval == Seconds{7},
          "interval override must apply to both profiles");
}
void protocol() {
    Config c;
    c.username = fake_user;
    auto inputs = srun_login_params(c, fake_password, token, campus.local_ip);
    std::map<std::string, std::string> data(inputs.begin(), inputs.end());
    check(data["password"] == "{MD5}2fe12b50fd2b7437cea5041b428c1356", "SRun HMAC fixture");
    check(data["info"] == "{SRBX1}lrn9ESXO5Wnb9CtYW7WVUsdwaHRIN0LIes38qRc3kCY+XQSfHL6YL67nGqasDsYj/"
                          "QiTyCbd3N1fs/Np2abicSSHUmjadMP3ck3TVRlJxfng5wja2kthaHfw/IvK+KdV0FWqgGIgBvduhvoC+YYqhRpmfuH=",
          "SRun XEncode/Base64 fixture including UTF-8");
    check(data["chksum"] == "26e0b42b8c58cd0107b900bf0fcc55958340f2b0", "SRun checksum fixture");
    check(with_query("http://example.test/x?a=1", {{"p", "a+b&c =?"}}) ==
          "http://example.test/x?a=1&p=a%2Bb%26c%20%3D%3F", "query punctuation encoding");
    check(same_portal("http://10.0.0.1:80/eportal/index.html?q=1", "http://10.0.0.1/eportal/login") &&
          !same_portal("http://10.0.0.1.bad.test/eportal/login", "http://10.0.0.1/eportal/login") &&
          !same_portal("http://10.0.0.1/profile", "http://10.0.0.1/eportal/login"),
          "portal redirect same-origin check");
    check(ipv4("172.30.255.42") && !ipv4("172.30.255.042") &&
          private_ipv4("172.30.255.42") && !private_ipv4("172.32.0.1"), "IPv4 validation");
}
void teaching() {
    Fixture f;
    auto m = f.monitor();
    f.http.script = {{status, signed_in}, {f.c.probe_url, online}};
    f.state(m, State::online);
    f.http.script = {{status, signed_in}, {f.c.probe_url, outage}};
    f.state(m, State::probe_unavailable);
    f.http.script = {{status, tls_failure}};
    f.state(m, State::tls_error);
    f.http.script = {{status, {200, "_({\"error\":\"ok\",\"error\":\"not_online_error\"})", {}}}};
    f.state(m, State::invalid_protocol);
    f.http.script = {{status, {200, "_({\"error\":\"ok\",\"user_name\":\"another-user\"})", {}}}};
    f.state(m, State::probe_unavailable);
    f.http.script = {{status, signed_out}};
    f.state(m, State::offline, true);
    check(f.password_reads == 0, "online/outage/check-only read credentials");

    f.http.script = {{status, signed_out}, {challenge, challenge_ok}, {login, signed_in},
                     {status, signed_out}, {status, signed_in}, {f.c.probe_url, outage},
                     {status, signed_in}, {f.c.probe_url, online}};
    f.state(m, State::recovered);
    check(f.waits == std::vector<int>({2, 4, 8}) && f.password_reads == 1, "SRun retry progression");
    unsigned sensitive = 0;
    for (const auto& call : f.http.calls) {
        if (call.sensitive) ++sensitive;
        for (const auto& item : call.params) check(item.second != fake_password, "SRun transmitted raw password");
    }
    check(sensitive == 2, "SRun challenge and login must be marked sensitive");
}
void dorm() {
    Fixture f(Profile::dorm);
    auto disabled = f.monitor();
    f.http.script = {{f.c.probe_url, f.captive()}};
    f.state(disabled, State::http_disabled);
    f.connected = false;
    f.state(disabled, State::no_network);
    check(!f.password_reads && !f.http.dialled, "HTTP opt-in and network guard must not fetch credentials");
    f.connected = true;
    f.c.allow_http = true;
    auto m = f.monitor();
    f.http.script = {{f.c.probe_url, f.captive()}};
    f.state(m, State::offline, true);
    f.http.script = {{f.c.probe_url, online}};
    f.state(m, State::online);
    f.http.script = {{f.c.probe_url, bad_probe}, {f.c.probe_url, online}};
    f.state(m, State::online);
    check(!f.password_reads && !f.http.dialled, "transient failure must not attempt login");
    f.waits.clear();
    f.http.can_connect = false;
    f.http.script = {{f.c.probe_url, outage}, {f.c.probe_url, outage}};
    f.state(m, State::portal_unavailable);
    check(f.waits == std::vector<int>({2}) && f.http.dialled == 1 && !f.password_reads,
          "two failed probes without a reachable portal");
    f.waits.clear();
    f.http.can_connect = true;
    f.http.script = {{f.c.probe_url, outage}, {f.c.probe_url, bad_probe},
                     {f.c.dorm_portal, {200, "dr1003({\"result\":1});", {}}},
                     {f.c.probe_url, online}};
    f.state(m, State::recovered);
    check(f.waits == std::vector<int>({2, 2}) && f.http.dialled == 2 && f.password_reads == 1,
          "dorm success after two failed probes and portal check");
    f.waits.clear();
    f.http.script = {{f.c.probe_url, f.captive()}, {f.c.dorm_portal, {200, "{\"result\":true}", {}}},
                     {f.c.probe_url, bad_probe}, {f.c.probe_url, outage}, {f.c.probe_url, bad_probe}};
    f.state(m, State::accepted_no_internet);
    check(f.waits == std::vector<int>({2, 4, 8}), "dorm incorrect post-login verification");
    const auto& sent = f.http.calls[f.http.calls.size() - 4];
    check(sent.sensitive && sent.params == Params({{"user_account", fake_user}, {"user_password", fake_password}}),
          "dorm login parameters");
    f.http.script = {{f.c.probe_url, f.captive()}, {f.c.dorm_portal, {200, "{\"result\":0,\"msg\":\"密码错误\"}", {}}}};
    f.state(m, State::auth_rejected);
    f.http.script = {{f.c.probe_url, f.captive()}};
    f.state(m, State::auth_paused);
    check(f.password_reads == 3, "explicit rejection must pause later submissions");
}

void direct_authentication() {
    Fixture teaching(Profile::teaching);
    teaching.connected = false;
    teaching.http.script = {{challenge, challenge_ok}, {login, signed_in}};
    const auto teaching_result = teaching.monitor().authenticate(campus);
    check(teaching_result.state == State::portal_accepted && teaching_result.success() &&
          teaching.http.script.empty() && teaching.waits.empty() && teaching.password_reads == 1,
          "direct SRun must use only challenge and login on the supplied interface");

    Fixture dorm(Profile::dorm);
    check(dorm.monitor().authenticate(campus).state == State::http_disabled && dorm.password_reads == 0,
          "direct ePortal must still enforce HTTP opt-in");
    dorm.c.allow_http = true;
    dorm.connected = false;
    dorm.http.script = {{dorm.c.dorm_portal, {200, "{\"result\":1}", {}}}};
    const auto dorm_result = dorm.monitor().authenticate(campus);
    check(dorm_result.state == State::portal_accepted && dorm_result.success() && dorm.http.script.empty() &&
          dorm.waits.empty() && dorm.http.dialled == 0 && dorm.password_reads == 1,
          "direct ePortal must send only the login on the supplied interface");
}

void scheduling() {
    Fixture f(Profile::dorm);
    auto m = f.monitor();
    for (int expected : {15, 30, 60, 120, 240, 480, 900, 900})
        check(m.next_delay({State::portal_unavailable}) == Seconds{expected}, "exponential backoff with cap");
    check(m.next_delay({State::recovered}) == Seconds{180} &&
          m.next_delay({State::portal_unavailable}) == Seconds{15} &&
          m.next_delay({State::no_network}) == Seconds{30}, "reset on recovery/physical disconnect");

    f.c.allow_http = true;
    f.keep_going = false;
    auto interrupted = f.monitor();
    f.http.script = {{f.c.probe_url, outage}};
    f.state(interrupted, State::stopped);
    f.have_password = false;
    f.http.script = {{f.c.probe_url, f.captive()}};
    f.state(interrupted, State::missing_password);
    check(f.password_reads == 1, "missing credential state");
}

#ifndef _WIN32
void linux_password() {
    Temporary temp;
    const char* old = std::getenv("HOME");
    const std::optional<std::string> previous = old ? std::optional<std::string>(old) : std::nullopt;
    struct Restore {
        const std::optional<std::string>& old;
        ~Restore() { if (old) setenv("HOME", old->c_str(), 1); else unsetenv("HOME"); }
    } restore{previous};
    check(setenv("HOME", temp.path.c_str(), 1) == 0, "cannot isolate test HOME");
    auto c = Fixture{}.c;
    check(!load_password(c), "fresh password store should be empty");
    store_password(c, fake_password);
    check(load_password(c) == fake_password, "Linux password round trip");
    auto dir = temp.path / ".config" / "szu-net";
    auto it = std::filesystem::directory_iterator(dir);
    check(it != std::filesystem::directory_iterator{}, "Linux password file not found");
    auto file = it->path();
    struct stat st{};
    check(stat(file.c_str(), &st) == 0 && (st.st_mode & 0777) == 0600, "Linux password permissions");
    check(chmod(file.c_str(), 0644) == 0, "cannot prepare insecure store fixture");
    bool blocked = false;
    try { (void)load_password(c); } catch (const std::runtime_error&) { blocked = true; }
    check(blocked, "must refuse globally readable stored password");
    c.profile = Profile::dorm;
    check(!load_password(c), "different profile must not share passwords");
}
#endif
}

int main() {
    try {
        CurlHttp init;
        config();
        protocol();
        teaching();
        dorm();
        direct_authentication();
        scheduling();
#ifndef _WIN32
        linux_password();
#endif
        std::cout << "INI, protocol, monitoring, scheduling and platform checks passed.\n";
    } catch (const std::exception& err) {
        std::cerr << err.what() << '\n';
        return 1;
    }
}
