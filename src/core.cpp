#include "szu.hpp"

#include <json/json.h>
#include <openssl/evp.h>
#include <openssl/hmac.h>

#include <algorithm>
#include <array>
#include <cstdint>
#include <initializer_list>
#include <memory>
#include <stdexcept>
#include <string_view>

namespace szu {
namespace {
constexpr char teaching_origin[] = "https://net.szu.edu.cn";
constexpr char status_path[] = "/cgi-bin/rad_user_info";
constexpr char challenge_path[] = "/cgi-bin/get_challenge";
constexpr char login_path[] = "/cgi-bin/srun_portal";
struct CleanString {
    std::string& value;
    ~CleanString() { wipe(value); }
};
struct CleanParams {
    Params& values;
    ~CleanParams() { for (auto& p : values) wipe(p.second); }
};
std::string_view trim(std::string_view s) {
    constexpr char spaces[] = " \t\r\n";
    auto start = s.find_first_not_of(spaces);
    if (start == std::string_view::npos) return {};
    return s.substr(start, s.find_last_not_of(spaces) - start + 1);
}
std::string lower(std::string s) {
    for (auto& ch : s) if (ch >= 'A' && ch <= 'Z') ch = static_cast<char>(ch + ('a' - 'A'));
    return s;
}
bool json_success_http(const Reply& r) {
    return r.error == TransportError::none && r.status >= 200 && r.status < 300;
}
std::optional<Json::Value> object(std::string_view text, bool srun) {
    text = trim(text);
    if (text.empty()) return std::nullopt;
    if (text.front() != '{') {
        if (text.back() == ';') {
            text.remove_suffix(1);
            text = trim(text);
        }
        const auto open = text.find('(');
        if (open == std::string_view::npos || text.back() != ')' || open == 0) return std::nullopt;
        const auto func = trim(text.substr(0, open));
        if (func.empty() || (srun && func != "_")) return std::nullopt;
        const auto ident = [](char ch) {
            return (ch >= 'a' && ch <= 'z') || (ch >= 'A' && ch <= 'Z') || ch == '_' || ch == '$';
        };
        if (!ident(func.front()) || !std::all_of(func.begin(), func.end(), [&](char c) {
            return ident(c) || (c >= '0' && c <= '9') || c == '.';
        })) return std::nullopt;
        text = trim(text.substr(open + 1, text.size() - open - 2));
    }
    if (text.empty() || text.front() != '{') return std::nullopt;
    Json::CharReaderBuilder builder;
    Json::CharReaderBuilder::strictMode(&builder.settings_);
    builder["stackLimit"] = 32;
    std::unique_ptr<Json::CharReader> reader(builder.newCharReader());
    Json::Value parsed;
    if (!reader->parse(text.data(), text.data() + text.size(), &parsed, nullptr) || !parsed.isObject())
        return std::nullopt;
    return parsed;
}
std::string field(const Json::Value& v, const char* key) {
    return v[key].isString() ? v[key].asString() : "";
}
bool one(const Json::Value& v) {
    return (v.isIntegral() && v.isUInt() && v.asUInt() == 1) ||
        (v.isBool() && v.asBool()) || (v.isString() && v.asString() == "1");
}
bool rejected(const Json::Value& v) {
    for (auto key : {"error", "ecode", "error_code", "res", "error_msg", "suc_msg", "msg", "message"}) {
        const auto x = lower(field(v, key));
        for (std::string_view token : {"password_error", "invalid credentials", "incorrect password", "invalid password",
                                     "wrong password", "password incorrect", "username or password",
                                     "密码错误", "密码不正确", "密码不匹配", "账号或密码", "账户或密码",
                                     "用户不存在", "账号不存在", "account does not exist", "user not found"})
            if (x.find(token) != std::string::npos) return true;
    }
    return false;
}
State reply_error(const Reply& r) {
    if (r.error == TransportError::tls) return State::tls_error;
    if (r.error == TransportError::blocked) return State::no_network;
    if (r.error == TransportError::cancelled) return State::stopped;
    if (r.error != TransportError::none || r.status >= 500 || r.status == 429) return State::portal_unavailable;
    return State::invalid_protocol;
}
std::string hex_digest(const unsigned char* data, unsigned count) {
    constexpr char hex[] = "0123456789abcdef";
    std::string out;
    out.reserve(2 * count);
    for (unsigned i = 0; i < count; ++i) {
        out += hex[data[i] >> 4];
        out += hex[data[i] & 15];
    }
    return out;
}
std::string quote_json(const std::string& value) {
    Json::StreamWriterBuilder writer;
    writer["indentation"] = "";
    writer["emitUTF8"] = true;
    return Json::writeString(writer, Json::Value(value));
}
std::vector<std::uint32_t> words(const std::string& input) {
    std::vector<std::uint32_t> out((input.size() + 3) / 4);
    for (std::size_t i = 0; i < input.size(); ++i)
        out[i / 4] |= static_cast<std::uint32_t>(static_cast<unsigned char>(input[i])) << (8 * (i % 4));
    return out;
}
// Protocol-compatible port; see THIRD_PARTY_NOTICES.md for code provenance.
std::string encoded_info(const std::string& json, const std::string& challenge) {
    auto value = words(json);
    value.push_back(static_cast<std::uint32_t>(json.size()));
    auto key = words(challenge);
    key.resize(4);
    const std::size_t n = value.size();
    std::uint32_t z = value.back(), sum = 0;
    for (std::size_t rounds = 6 + 52 / n; rounds; --rounds) {
        sum += UINT32_C(0x9e3779b9);
        const auto e = (sum >> 2) & 3;
        for (std::size_t p = 0; p < n; ++p) {
            const auto y = value[(p + 1) % n];
            const auto mix = ((z >> 5) ^ (y << 2)) + (((y >> 3) ^ (z << 4)) ^ (sum ^ y))
                             + (key[(p & 3) ^ e] ^ z);
            z = (value[p] += mix);
        }
    }
    constexpr char alphabet[] = "LVoJPiCN2R8G90yg+hmFHuacZ1OWMnrsSTXkYpUq/3dlbfKwv6xztjI7DeBE45QA";
    auto byte_at = [&](std::size_t i) { return (value[i / 4] >> (8 * (i % 4))) & 255; };
    std::string out = "{SRBX1}";
    const auto len = n * 4;
    for (std::size_t i = 0; i < len; i += 3) {
        const auto a = byte_at(i);
        const auto b = i + 1 < len ? byte_at(i + 1) : 0;
        const auto c = i + 2 < len ? byte_at(i + 2) : 0;
        out += alphabet[a >> 2];
        out += alphabet[((a & 3) << 4) | (b >> 4)];
        out += i + 1 < len ? alphabet[((b & 15) << 2) | (c >> 6)] : '=';
        out += i + 2 < len ? alphabet[c & 63] : '=';
    }
    return out;
}
bool valid_challenge(const std::string& s) {
    return !s.empty() && s.size() <= 256 &&
        std::all_of(s.begin(), s.end(), [](unsigned char ch) { return ch >= 33 && ch <= 126; });
}
struct Probe {
    bool online, captive;
    TransportError error;
};
Probe check_probe(const Config& cfg, Http& http, const Network& net) {
    const auto r = http.get(net, cfg.probe_url);
    return {r.error == TransportError::none && r.status == cfg.probe_status &&
            trim(r.body) == cfg.probe_body,
            r.error == TransportError::none && r.status >= 300 && r.status < 400 &&
            same_portal(r.location, cfg.dorm_portal), r.error};
}
struct Session {
    State state;
    bool confirmed = false;
};
Session teaching_status(const Config& cfg, Http& http, const Network& net) {
    const auto r = http.get(net, std::string(teaching_origin) + status_path, {{"callback", "_"}});
    if (!json_success_http(r)) return {reply_error(r)};
    const auto v = object(r.body, true);
    if (!v) return {State::invalid_protocol};
    const auto error = lower(field(*v, "error"));
    const auto result = lower(field(*v, "res"));
    if (error == "not_online_error" || result == "not_online_error") return {State::offline, true};
    if (error == "ok" || result == "ok") {
        const auto account = field(*v, "user_name");
        if (!account.empty() && account != cfg.username) return {State::probe_unavailable};
        return {State::online, true};
    }
    return {State::invalid_protocol};
}
State login_srun(const Config& cfg, Http& http, const Network& net, const std::string& password) {
    auto response = http.get(net, std::string(teaching_origin) + challenge_path,
                             {{"callback", "_"}, {"username", cfg.username}, {"ip", ""}}, true);
    if (!json_success_http(response)) return reply_error(response);
    CleanString clean_challenge_reply{response.body};
    auto data = object(response.body, true);
    if (!data) return State::invalid_protocol;
    if (rejected(*data)) return State::auth_rejected;
    auto error = lower(field(*data, "error"));
    auto challenge = field(*data, "challenge");
    CleanString clean_challenge{challenge};
    auto ip = field(*data, "client_ip");
    if (!error.empty() && error != "ok") return State::invalid_protocol;
    if (!valid_challenge(challenge) || !ipv4(ip) || ip == "0.0.0.0") return State::invalid_protocol;
    auto params = srun_login_params(cfg, password, challenge, ip);
    CleanParams clean_params{params};
    response = http.get(net, std::string(teaching_origin) + login_path, params, true);
    if (!json_success_http(response)) return reply_error(response);
    data = object(response.body, true);
    if (!data) return State::invalid_protocol;
    if (rejected(*data)) return State::auth_rejected;
    error = lower(field(*data, "error"));
    const auto result = lower(field(*data, "res"));
    if (error == "ok" || result == "ok" || one((*data)["st"]) || error == "ip_already_online_error")
        return State::portal_accepted;
    return State::invalid_protocol;
}
State login_dorm(const Config& cfg, Http& http, const Network& net, const std::string& password) {
    Params params{{"user_account", cfg.username}, {"user_password", password}};
    CleanParams clean_params{params};
    auto r = http.get(net, cfg.dorm_portal, params, true);
    CleanString clean_body{r.body};
    if (!json_success_http(r)) return reply_error(r);
    auto data = object(r.body, false);
    if (!data) return State::invalid_protocol;
    if (rejected(*data)) return State::auth_rejected;
    const auto msg = lower(field(*data, "msg"));
    if (one((*data)["result"]) || msg == "success" || msg == "认证成功" || msg == "登录成功" ||
        msg == "您已登录" || msg == "already online")
        return State::portal_accepted;
    return State::invalid_protocol;
}
std::optional<State> dorm_portal_error(const Config& cfg) {
    const auto portal = parse_url(cfg.dorm_portal);
    if (!portal || portal->had_query || portal->path == "/" ||
        (portal->scheme == "http" && !private_ipv4(portal->host)))
        return State::invalid_protocol;
    if (portal->scheme == "http" && !cfg.allow_http) return State::http_disabled;
    return std::nullopt;
}
bool special_probe_error(TransportError e) {
    return e == TransportError::tls || e == TransportError::blocked || e == TransportError::cancelled;
}
} // namespace

Params srun_login_params(const Config& cfg, const std::string& password,
                         const std::string& challenge, const std::string& ip) {
    std::array<unsigned char, EVP_MAX_MD_SIZE> digest{};
    unsigned size = 0;
    if (!HMAC(EVP_md5(), challenge.data(), static_cast<int>(challenge.size()),
              reinterpret_cast<const unsigned char*>(password.data()), password.size(), digest.data(), &size))
        throw std::runtime_error("SRun requires HMAC-MD5 support from OpenSSL");
    auto md5 = hex_digest(digest.data(), size);
    CleanString clean_md5{md5};
    auto secret_json = quote_json(password);
    CleanString clean_quote{secret_json};
    std::string json;
    CleanString clean_json{json};
    json.reserve(128 + cfg.username.size() * 6 + secret_json.size());
    json += "{\"username\":";
    json += quote_json(cfg.username);
    json += ",\"password\":";
    json += secret_json;
    json += ",\"ip\":" + quote_json(ip) + ",\"acid\":" + quote_json(cfg.ac_id) + ",\"enc_ver\":\"srun_bx1\"}";
    auto info = encoded_info(json, challenge);
    CleanString clean_info{info};
    std::string input;
    CleanString clean_input{input};
    input.reserve(7 * challenge.size() + cfg.username.size() + md5.size() + cfg.ac_id.size() + ip.size() + 4 + info.size());
    for (std::string_view part : std::initializer_list<std::string_view>{cfg.username, md5, cfg.ac_id, ip, "200", "1", info}) {
        input += challenge;
        input += part;
    }
    if (!EVP_Digest(input.data(), input.size(), digest.data(), &size, EVP_sha1(), nullptr))
        throw std::runtime_error("SRun requires SHA-1 support from OpenSSL");
#ifdef _WIN32
    constexpr char os[] = "Windows";
#else
    constexpr char os[] = "Linux";
#endif
    return {{"callback", "_"}, {"action", "login"}, {"username", cfg.username},
            {"password", "{MD5}" + md5}, {"os", os}, {"name", os}, {"double_stack", "0"},
            {"info", info}, {"chksum", hex_digest(digest.data(), size)}, {"ac_id", cfg.ac_id}, {"ip", ip},
            {"n", "200"}, {"type", "1"}};
}

const char* state_message(State state) {
    switch (state) {
    case State::online: return "Network is online.";
    case State::recovered: return "Authentication succeeded and Internet access recovered.";
    case State::no_network: return "Expected IPv4 interface and gateway are not connected.";
    case State::offline: return "Network is offline or requires authentication.";
    case State::probe_unavailable: return "Cannot verify Internet access or the expected session; no login submitted.";
    case State::http_disabled: return "Dorm portal uses plaintext HTTP; login is disabled by configuration.";
    case State::missing_password: return "No password stored for this profile/account; run --set-password.";
    case State::portal_unavailable: return "Campus portal is temporarily unreachable.";
    case State::tls_error: return "TLS verification or handshake failed; no insecure fallback.";
    case State::invalid_protocol: return "Campus portal returned an unexpected response.";
    case State::auth_rejected: return "Campus portal rejected the credentials; automatic login paused. Fix credentials and restart.";
    case State::auth_paused: return "Automatic login remains paused for rejected credentials.";
    case State::portal_accepted: return "Campus portal accepted the authentication request.";
    case State::accepted_no_internet: return "Portal accepted login, but Internet access has not recovered.";
    case State::stopped: return "Stopped.";
    }
    return "Unknown state.";
}
Monitor::Monitor(Config c, Http& http, SelectNetwork select, Password password, Pause pause)
    : cfg_(std::move(c)), http_(http), select_(std::move(select)), password_(std::move(password)), pause_(std::move(pause)) {}
State Monitor::login(const Network& net) {
    if (rejected_) return State::auth_paused;
    auto pass = password_();
    if (!pass) return State::missing_password;
    CleanString clean_pass{*pass};
    const auto result = cfg_.profile == Profile::teaching
        ? login_srun(cfg_, http_, net, *pass)
        : login_dorm(cfg_, http_, net, *pass);
    if (result == State::auth_rejected) rejected_ = true;
    return result;
}

Result Monitor::authenticate(const Network& net) {
    if (cfg_.profile == Profile::dorm) {
        if (const auto error = dorm_portal_error(cfg_)) return {*error};
    }
    return {login(net)};
}

Result Monitor::cycle(bool check_only) {
    const auto net = select_();
    if (!net) return {State::no_network};
    if (cfg_.profile == Profile::teaching) {
        const auto session = teaching_status(cfg_, http_, *net);
        if (!session.confirmed) return {session.state};
        if (session.state == State::online) {
            const auto probe = check_probe(cfg_, http_, *net);
            if (special_probe_error(probe.error)) return {reply_error({0, {}, {}, probe.error})};
            return {probe.online ? State::online : State::probe_unavailable};
        }
        if (check_only) return {State::offline};
    } else {
        auto probe = check_probe(cfg_, http_, *net);
        if (probe.online) return {State::online};
        if (special_probe_error(probe.error)) return {reply_error({0, {}, {}, probe.error})};
        if (check_only) return {State::offline};
        if (const auto error = dorm_portal_error(cfg_)) return {*error};
        if (!probe.captive) {
            if (!pause_(Seconds{2})) return {State::stopped};
            probe = check_probe(cfg_, http_, *net);
            if (probe.online) return {State::online};
            if (special_probe_error(probe.error)) return {reply_error({0, {}, {}, probe.error})};
        }
        if (!probe.captive && !http_.reachable(*net, cfg_.dorm_portal)) return {State::portal_unavailable};
    }
    const auto result = login(*net);
    if (result != State::portal_accepted) return {result};
    for (auto wait : {2, 4, 8}) {
        if (!pause_(Seconds{wait})) return {State::stopped};
        if (cfg_.profile == Profile::teaching) {
            const auto session = teaching_status(cfg_, http_, *net);
            if (session.state == State::no_network || session.state == State::stopped || session.state == State::tls_error)
                return {session.state};
            if (session.state != State::online) continue;
        }
        const auto probe = check_probe(cfg_, http_, *net);
        if (special_probe_error(probe.error)) return {reply_error({0, {}, {}, probe.error})};
        if (probe.online) return {State::recovered};
    }
    return {State::accepted_no_internet};
}
Seconds Monitor::next_delay(Result r) {
    switch (r.state) {
    case State::online: case State::recovered: case State::portal_accepted: case State::http_disabled:
    case State::auth_rejected: case State::auth_paused: case State::missing_password:
        retries_ = 0;
        return cfg_.interval;
    case State::no_network:
        retries_ = 0;
        return std::min(cfg_.interval, Seconds{30});
    default:
        const auto delay = Seconds{std::min(900, 15 * (1 << retries_))};
        if (retries_ < 6) ++retries_;
        return delay;
    }
}
} // namespace szu
