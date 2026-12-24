#include "szu.hpp"

#include <curl/curl.h>

#include <algorithm>
#include <array>
#include <charconv>
#include <fstream>
#include <map>
#include <memory>
#include <stdexcept>
#include <string_view>

#ifdef _WIN32
#include <windows.h>
#include <wincrypt.h>

namespace {
std::string dpapi(std::string input, bool encrypt) {
    DWORD size = 0;
    if (!encrypt) {
        std::string decoded(input.size(), 0);
        size = static_cast<DWORD>(decoded.size());
        if (!CryptStringToBinaryA(input.data(), size, CRYPT_STRING_HEX,
                reinterpret_cast<BYTE*>(decoded.data()), &size, nullptr, nullptr) || !size)
            throw std::runtime_error("Invalid DPAPI password. Re-enter password in config.ini.");
        decoded.resize(size);
        input.swap(decoded);
    }
    DATA_BLOB in{static_cast<DWORD>(input.size()), reinterpret_cast<BYTE*>(input.data())}, out{};
    BOOL ok = encrypt
        ? CryptProtectData(&in, nullptr, nullptr, nullptr, nullptr, CRYPTPROTECT_UI_FORBIDDEN, &out)
        : CryptUnprotectData(&in, nullptr, nullptr, nullptr, nullptr, CRYPTPROTECT_UI_FORBIDDEN, &out);
    if (!ok) throw std::runtime_error("DPAPI failed. Check Windows account or re-enter password.");
    std::unique_ptr<void, decltype(&LocalFree)> guard(out.pbData, LocalFree);
    if (!encrypt) {
        std::string plain(reinterpret_cast<char*>(out.pbData), out.cbData);
        SecureZeroMemory(out.pbData, out.cbData);
        return plain;
    }
    std::string result = "dpapi:";
    constexpr char hex[] = "0123456789abcdef";
    for (DWORD i = 0; i < out.cbData; ++i) {
        result += hex[out.pbData[i] >> 4];
        result += hex[out.pbData[i] & 15];
    }
    return result;
}

void save_protected(const std::filesystem::path& path, const std::string& bytes) {
    auto tmp = path;
    tmp += L".tmp." + std::to_wstring(GetCurrentProcessId()) + L"." + std::to_wstring(GetCurrentThreadId());
    HANDLE h = CreateFileW(tmp.c_str(), GENERIC_WRITE, 0, nullptr, CREATE_NEW, FILE_ATTRIBUTE_NORMAL, nullptr);
    if (h == INVALID_HANDLE_VALUE) throw std::runtime_error("Cannot save encrypted INI. Check folder permissions.");
    DWORD written = 0;
    bool ok = WriteFile(h, bytes.data(), static_cast<DWORD>(bytes.size()), &written, nullptr)
              && written == bytes.size() && FlushFileBuffers(h);
    CloseHandle(h);
    if (!ok || !ReplaceFileW(path.c_str(), tmp.c_str(), nullptr, 0, nullptr, nullptr)) {
        DeleteFileW(tmp.c_str());
        throw std::runtime_error("Cannot replace config.ini with encrypted INI.");
    }
}
}
#endif

namespace szu {
std::string native_user_agent() {
#ifdef _WIN32
    const char* os = "Windows";
#else
    const char* os = "Linux";
#endif
#if defined(_M_ARM64) || defined(__aarch64__)
    const char* arch = "arm64";
#elif defined(_M_X64) || defined(__x86_64__)
    const char* arch = "x64";
#elif defined(_M_IX86) || defined(__i386__)
    const char* arch = "x86";
#else
    const char* arch = "unknown";
#endif
    return std::string("SZU-Net/0.1.0 (") + os + "; " + arch + ")";
}

namespace {
std::string trim(const std::string& s) {
    auto start = s.find_first_not_of(" \t\r\n");
    if (start == std::string::npos) return {};
    return s.substr(start, s.find_last_not_of(" \t\r\n") - start + 1);
}
int number(const std::string& s, int low, int high, const char* field) {
    int value = 0;
    auto end = s.data() + s.size();
    auto result = std::from_chars(s.data(), end, value);
    if (result.ec != std::errc{} || result.ptr != end || value < low || value > high)
        throw std::runtime_error(std::string("Invalid ") + field);
    return value;
}
std::optional<std::array<int, 4>> octets(std::string_view ip) {
    std::array<int, 4> out{};
    for (std::size_t i = 0; i < out.size(); ++i) {
        auto dot = ip.find('.');
        if ((dot == std::string_view::npos) != (i == 3)) return std::nullopt;
        auto field = ip.substr(0, dot);
        if (field.empty() || field.size() > 3 || (field.size() > 1 && field[0] == '0')) return std::nullopt;
        auto end = field.data() + field.size();
        auto p = std::from_chars(field.data(), end, out[i]);
        if (p.ec != std::errc{} || p.ptr != end || out[i] < 0 || out[i] > 255 ||
            field.front() < '0' || field.front() > '9') return std::nullopt;
        if (i != 3) ip.remove_prefix(dot + 1);
    }
    return out;
}
std::string url_field(CURLU* handle, CURLUPart part, unsigned flags = 0) {
    char* data = nullptr;
    if (curl_url_get(handle, part, &data, flags) != CURLUE_OK) return {};
    std::unique_ptr<char, decltype(&curl_free)> guard(data, curl_free);
    return data;
}
}

const char* profile_name(Profile p) { return p == Profile::teaching ? "teaching" : "dorm"; }
bool ipv4(const std::string& ip) { return octets(ip).has_value(); }
bool private_ipv4(const std::string& ip) {
    auto o = octets(ip);
    return o && ((*o)[0] == 10 || ((*o)[0] == 172 && (*o)[1] >= 16 && (*o)[1] <= 31) ||
                 ((*o)[0] == 192 && (*o)[1] == 168));
}

std::optional<Url> parse_url(const std::string& input) {
    if (input.size() > 2048 || std::any_of(input.begin(), input.end(),
        [](unsigned char c) { return c <= 32 || c >= 127 || c == '#' || c == 92; }))
        return std::nullopt;
    if (input.rfind("http://", 0) != 0 && input.rfind("https://", 0) != 0) return std::nullopt;
    std::unique_ptr<CURLU, decltype(&curl_url_cleanup)> handle(curl_url(), curl_url_cleanup);
    if (!handle || curl_url_set(handle.get(), CURLUPART_URL, input.c_str(), CURLU_DISALLOW_USER) != CURLUE_OK)
        return std::nullopt;
    Url url;
    url.scheme = url_field(handle.get(), CURLUPART_SCHEME);
    url.host = url_field(handle.get(), CURLUPART_HOST);
    std::transform(url.host.begin(), url.host.end(), url.host.begin(), [](unsigned char c) {
        return static_cast<char>(c >= 'A' && c <= 'Z' ? c + ('a' - 'A') : c);
    });
    if (url.host.empty() || url.host.front() == '[' || url.host.find('%') != std::string::npos) return std::nullopt;
    url.port = url_field(handle.get(), CURLUPART_PORT, CURLU_DEFAULT_PORT);
    url.path = url_field(handle.get(), CURLUPART_PATH);
    url.query = url_field(handle.get(), CURLUPART_QUERY);
    url.had_query = input.find('?') != std::string::npos;
    return url;
}

bool same_portal(const std::string& location, const std::string& portal) {
    const auto found = parse_url(location);
    const auto want = parse_url(portal);
    return found && want && found->scheme == want->scheme && found->host == want->host &&
           found->port == want->port &&
           (found->path == want->path || found->path.rfind("/eportal/", 0) == 0);
}

Seconds parse_interval(const std::string& value) {
    return Seconds(number(value, 5, 86400, "interval_seconds (expected 5-86400 seconds)"));
}

std::vector<Config> read_config(const std::filesystem::path& path, std::optional<Profile> profile_override,
                                std::optional<Seconds> interval_override) {
    std::ifstream file(path, std::ios::binary);
    if (!file) throw std::runtime_error("Cannot open config.ini. Run from its directory or use --config PATH.");
    constexpr std::size_t max_ini = 64 * 1024;
    std::string data(max_ini + 1, '\0');
    file.read(data.data(), static_cast<std::streamsize>(data.size()));
    if (file.bad() || static_cast<std::size_t>(file.gcount()) > max_ini)
        throw std::runtime_error("Cannot read INI or it exceeds 64 KiB");
    data.resize(static_cast<std::size_t>(file.gcount()));
    file.close();
#ifdef _WIN32
    auto protected_ini = data;
    std::size_t shift = data.size();
#endif
    if (data.rfind("\xef\xbb\xbf", 0) == 0) data.erase(0, 3);
    if (data.find('\0') != std::string::npos) throw std::runtime_error("INI contains a NUL byte");

    std::map<std::pair<std::string, std::string>, std::string> values;
    const std::map<std::string, std::vector<std::string>> allowed{
        {"general", {"profile", "interval_seconds", "user_agent"}},
        {"teaching", {"username", "password", "interface", "gateway_ipv4", "ac_id"}},
        {"dorm", {"username", "password", "interface", "gateway_ipv4", "portal_url", "allow_insecure_http"}},
        {"probe", {"url", "expected_status", "expected_body"}}};
#ifdef _WIN32
    shift -= data.size();
    bool changed = false;
#endif
    std::string group;
    std::size_t line_no = 0;
    for (std::size_t start = 0; start < data.size();) {
#ifdef _WIN32
        auto offset = start;
#endif
        ++line_no;
        auto end = data.find('\n', start);
        auto line = trim(data.substr(start, end == std::string::npos ? end : end - start));
        start = end == std::string::npos ? data.size() : end + 1;
        if (line.empty() || line[0] == '#' || line[0] == ';') continue;
        if (line.front() == '[' && line.back() == ']') {
            group = trim(line.substr(1, line.size() - 2));
            if (allowed.count(group)) continue;
        } else if (auto eq = line.find('='); eq != std::string::npos && allowed.count(group)) {
            auto key = trim(line.substr(0, eq));
            const auto& keys = allowed.at(group);
            if (std::find(keys.begin(), keys.end(), key) != keys.end() &&
                values.emplace(std::make_pair(group, key), trim(line.substr(eq + 1))).second) {
#ifdef _WIN32
                auto& value = values.at({group, key});
                if (key == "password" && !value.empty()) {
                    if (value.rfind("dpapi:", 0) == 0) {
                        value = dpapi(value.substr(6), false);
                    } else {
                        if (value.size() > 1024) throw std::runtime_error("Password too long");
                        auto encrypted = dpapi(value, true);
                        auto pos = data.find(value, data.find('=', offset) + 1);
                        protected_ini.replace(pos + shift, value.size(), encrypted);
                        shift += encrypted.size() - value.size();
                        changed = true;
                    }
                }
#endif
                continue;
            }
        }
        throw std::runtime_error("Unknown, malformed, or duplicate INI entry at line " + std::to_string(line_no));
    }
    const auto get = [&values](const std::string& s, const std::string& k, const std::string& fallback = "") {
        auto it = values.find({s, k});
        return it == values.end() ? fallback : it->second;
    };
    Config c;
    auto profile = get("general", "profile", "teaching");
    if (profile != "teaching" && profile != "dorm" && profile != "auto")
        throw std::runtime_error("profile must be auto, teaching, or dorm");
    if (profile_override) profile = profile_name(*profile_override);
    c.user_agent = get("general", "user_agent", c.user_agent);
    if (c.user_agent.empty()) c.user_agent = native_user_agent();
    if (c.user_agent.size() > 512 ||
        std::any_of(c.user_agent.begin(), c.user_agent.end(), [](unsigned char ch) { return ch < 32 || ch > 126; }))
        throw std::runtime_error("Invalid user_agent: expected 1-512 printable ASCII characters");
    c.interval = interval_override ? *interval_override : parse_interval(get("general", "interval_seconds", "180"));

    c.ac_id = std::to_string(number(get("teaching", "ac_id", c.ac_id), 1, 65535, "ac_id"));
    c.dorm_portal = get("dorm", "portal_url", c.dorm_portal);
    auto allow = get("dorm", "allow_insecure_http", "false");
    if (allow != "true" && allow != "false") throw std::runtime_error("allow_insecure_http must be true or false");
    c.allow_http = allow == "true";
    auto portal = parse_url(c.dorm_portal);
    if (!portal || portal->had_query || portal->path == "/" ||
        (portal->scheme == "http" && !private_ipv4(portal->host)))
        throw std::runtime_error("portal_url must be an HTTPS endpoint or a private IPv4 HTTP endpoint without a query");
    c.probe_url = get("probe", "url", c.probe_url);
    if (!parse_url(c.probe_url)) throw std::runtime_error("Invalid probe URL");
    c.probe_status = number(get("probe", "expected_status", "200"), 200, 299, "expected_status");
    c.probe_body = get("probe", "expected_body", c.probe_body);

    std::vector<Config> profiles;
    for (auto candidate : {Profile::teaching, Profile::dorm}) {
        const std::string section = profile_name(candidate);
        if (profile != "auto" && profile != section) continue;
        c.profile = candidate;
        c.username = get(section, "username");
        c.password = get(section, "password");
        if (c.password.size() > 1024 || c.password.find_first_of("\r\n") != std::string::npos)
            throw std::runtime_error("Invalid password in [" + section + "]");
        c.interface_id = get(section, "interface");
        if (c.interface_id.empty()) c.interface_id = "auto";
        c.gateway = get(section, "gateway_ipv4");
        if (c.username.empty() || c.username.size() > 253 ||
            std::any_of(c.username.begin(), c.username.end(), [](unsigned char x) { return x < 32 || x == 127; }))
            throw std::runtime_error("Set username in [" + section + "]");
        if (!ipv4(c.gateway) || c.gateway == "0.0.0.0")
            throw std::runtime_error("Set gateway_ipv4 in [" + section + "] from --list-networks");
        profiles.push_back(c);
    }
#ifdef _WIN32
    if (changed) {
        if (protected_ini.size() > max_ini) throw std::runtime_error("Encrypted INI exceeds 64 KiB");
        save_protected(path, protected_ini);
    }
#endif
    return profiles;
}
} // namespace szu
