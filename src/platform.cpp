#ifdef _WIN32
#include <winsock2.h>
#include <ws2tcpip.h>
#include <windows.h>
#include <iphlpapi.h>
#include <wincred.h>
#else
#include <arpa/inet.h>
#include <fcntl.h>
#include <ifaddrs.h>
#include <net/if.h>
#include <net/route.h>
#include <sys/stat.h>
#include <termios.h>
#include <unistd.h>
#endif

#include "szu.hpp"
#include <openssl/crypto.h>
#include <openssl/evp.h>
#include <algorithm>
#include <array>
#include <cerrno>
#include <cstdlib>
#include <fstream>
#include <iostream>
#include <memory>
#include <sstream>
#include <stdexcept>

namespace szu {
namespace {
constexpr std::size_t password_limit = 1024;
std::string addr_text(const sockaddr* a) {
    if (!a || a->sa_family != AF_INET) return {};
    char buf[INET_ADDRSTRLEN]{};
    const auto* v = reinterpret_cast<const sockaddr_in*>(a);
#ifdef _WIN32
    return InetNtopA(AF_INET, &v->sin_addr, buf, sizeof(buf)) ? buf : "";
#else
    return inet_ntop(AF_INET, &v->sin_addr, buf, sizeof(buf)) ? buf : "";
#endif
}
bool usable_ip(const std::string& ip) {
    return !ip.empty() && ip != "0.0.0.0" && ip.rfind("127.", 0) != 0 && ip.rfind("169.254.", 0) != 0;
}
bool valid_password(const std::string& password) {
    return !password.empty() && password.size() <= password_limit &&
           password.find_first_of("\0\r\n", 0, 3) == std::string::npos;
}
#ifdef _WIN32
std::string utf8(const std::wstring& input) {
    if (input.empty()) return {};
    auto n = WideCharToMultiByte(CP_UTF8, WC_ERR_INVALID_CHARS, input.data(), static_cast<int>(input.size()),
                                 nullptr, 0, nullptr, nullptr);
    if (!n) throw std::runtime_error("Cannot convert Windows text to UTF-8");
    std::string out(static_cast<std::size_t>(n), '\0');
    if (!WideCharToMultiByte(CP_UTF8, WC_ERR_INVALID_CHARS, input.data(), static_cast<int>(input.size()),
                            out.data(), n, nullptr, nullptr))
        throw std::runtime_error("Cannot convert Windows text to UTF-8");
    return out;
}
std::wstring wide(const std::string& input) {
    auto n = MultiByteToWideChar(CP_UTF8, MB_ERR_INVALID_CHARS, input.data(), static_cast<int>(input.size()),
                                 nullptr, 0);
    if (!n) throw std::runtime_error("Expected UTF-8 text");
    std::wstring out(static_cast<std::size_t>(n), L'\0');
    if (!MultiByteToWideChar(CP_UTF8, MB_ERR_INVALID_CHARS, input.data(), static_cast<int>(input.size()),
                             out.data(), n)) throw std::runtime_error("Expected UTF-8 text");
    return out;
}
std::wstring credential_name(const Config& c) {
    return wide(std::string("szu-net/") + profile_name(c.profile) + "/" + c.username);
}
#else
struct Fd {
    int value = -1;
    explicit Fd(int n) : value(n) {}
    ~Fd() { if (value >= 0) close(value); }
    Fd(const Fd&) = delete;
    Fd& operator=(const Fd&) = delete;
};
std::filesystem::path secret_dir() {
    const char* home = std::getenv("HOME");
    if (!home || !*home || !std::filesystem::path(home).is_absolute())
        throw std::runtime_error("An absolute HOME is required for the password store");
    return std::filesystem::path(home) / ".config" / "szu-net";
}
std::filesystem::path secret_path(const Config& config) {
    std::array<unsigned char, EVP_MAX_MD_SIZE> digest{};
    unsigned len = 0;
    if (!EVP_Digest(config.username.data(), config.username.size(), digest.data(), &len, EVP_sha256(), nullptr))
        throw std::runtime_error("Cannot prepare password store path");
    std::string name = std::string(profile_name(config.profile)) + "-";
    constexpr char hex[] = "0123456789abcdef";
    for (unsigned i = 0; i < len; ++i) {
        name += hex[digest[i] >> 4];
        name += hex[digest[i] & 15];
    }
    return secret_dir() / (name + ".secret");
}
bool check_dir(const std::filesystem::path& dir) {
    struct stat st{};
    if (lstat(dir.c_str(), &st) != 0) {
        if (errno == ENOENT) return false;
        throw std::runtime_error("Cannot inspect Linux password directory");
    }
    if (!S_ISDIR(st.st_mode) || st.st_uid != geteuid() || (st.st_mode & 0777) != 0700)
        throw std::runtime_error("Linux password directory must be owned by the current user with mode 0700");
    return true;
}
#endif
}

std::vector<Network> list_networks() {
    std::vector<Network> out;
#ifdef _WIN32
    ULONG size = 15 * 1024;
    std::vector<unsigned char> buffer(size);
    auto* first = reinterpret_cast<PIP_ADAPTER_ADDRESSES>(buffer.data());
    constexpr ULONG flags = GAA_FLAG_INCLUDE_GATEWAYS | GAA_FLAG_SKIP_ANYCAST | GAA_FLAG_SKIP_MULTICAST;
    auto err = GetAdaptersAddresses(AF_INET, flags, nullptr, first, &size);
    for (int retry = 0; err == ERROR_BUFFER_OVERFLOW && retry < 3; ++retry) {
        buffer.resize(size);
        first = reinterpret_cast<PIP_ADAPTER_ADDRESSES>(buffer.data());
        err = GetAdaptersAddresses(AF_INET, flags, nullptr, first, &size);
    }
    if (err == ERROR_NO_DATA) return out;
    if (err != NO_ERROR) throw std::runtime_error("Cannot enumerate Windows network adapters");
    for (auto* a = first; a; a = a->Next) {
        if (!a->IfIndex || !a->AdapterName || a->OperStatus != IfOperStatusUp ||
            a->IfType == IF_TYPE_SOFTWARE_LOOPBACK) continue;
        for (auto* g = a->FirstGatewayAddress; g; g = g->Next) {
            auto gateway = addr_text(g->Address.lpSockaddr);
            if (!usable_ip(gateway)) continue;
            for (auto* ip = a->FirstUnicastAddress; ip; ip = ip->Next) {
                auto local = addr_text(ip->Address.lpSockaddr);
                if (ip->DadState != IpDadStatePreferred || !usable_ip(local)) continue;
                out.push_back({a->AdapterName, a->FriendlyName ? utf8(a->FriendlyName) : a->AdapterName,
                               local, gateway, static_cast<unsigned>(a->IfIndex)});
            }
        }
    }
#else
    std::ifstream routes("/proc/net/route");
    if (!routes) throw std::runtime_error("Cannot read Linux IPv4 route table");
    std::vector<std::pair<std::string, std::string>> defaults;
    std::string line;
    std::getline(routes, line);
    while (std::getline(routes, line)) {
        std::istringstream row(line);
        std::string id, dst, hop;
        unsigned flags = 0;
        if (!(row >> id >> dst >> hop >> std::hex >> flags) ||
            dst != "00000000" || hop.size() != 8 || (flags & (RTF_UP | RTF_GATEWAY)) != (RTF_UP | RTF_GATEWAY))
            continue;
        sockaddr_in gateway{};
        gateway.sin_family = AF_INET;
        gateway.sin_addr.s_addr = static_cast<in_addr_t>(std::stoul(hop, nullptr, 16));
        auto text = addr_text(reinterpret_cast<const sockaddr*>(&gateway));
        if (usable_ip(text)) defaults.emplace_back(id, std::move(text));
    }
    if (defaults.empty()) return out;
    ifaddrs* raw = nullptr;
    if (getifaddrs(&raw) != 0) throw std::runtime_error("Cannot enumerate Linux network interfaces");
    std::unique_ptr<ifaddrs, decltype(&freeifaddrs)> addrs(raw, freeifaddrs);
    for (auto* a = raw; a; a = a->ifa_next) {
        if (!(a->ifa_flags & IFF_UP) || !(a->ifa_flags & IFF_RUNNING) || (a->ifa_flags & IFF_LOOPBACK)) continue;
        auto ip = addr_text(a->ifa_addr);
        if (!usable_ip(ip)) continue;
        auto idx = if_nametoindex(a->ifa_name);
        if (!idx) continue;
        for (const auto& route : defaults) {
            if (route.first == a->ifa_name)
                out.push_back({route.first, route.first, ip, route.second, idx});
        }
    }
#endif
    return out;
}
std::optional<Network> match_network(const Config& config) {
    for (auto& network : list_networks()) {
        if (network.id == config.interface_id && network.gateway == config.gateway) return network;
    }
    return std::nullopt;
}
bool is_same_network(const Network& previous) {
    for (const auto& n : list_networks()) {
        if (n.id == previous.id && n.gateway == previous.gateway &&
            n.index == previous.index && n.local_ip == previous.local_ip) return true;
    }
    return false;
}
void wipe(std::string& value) {
    if (!value.empty()) OPENSSL_cleanse(value.data(), value.size());
    value.clear();
}
std::optional<std::string> load_password(const Config& c) {
    std::string result;
#ifdef _WIN32
    PCREDENTIALW raw = nullptr;
    const auto target = credential_name(c);
    if (!CredReadW(target.c_str(), CRED_TYPE_GENERIC, 0, &raw)) {
        if (GetLastError() == ERROR_NOT_FOUND) return std::nullopt;
        throw std::runtime_error("Cannot read Windows Credential Manager");
    }
    auto release = [](CREDENTIALW* p) {
        if (p->CredentialBlob && p->CredentialBlobSize) SecureZeroMemory(p->CredentialBlob, p->CredentialBlobSize);
        CredFree(p);
    };
    std::unique_ptr<CREDENTIALW, decltype(release)> guard(raw, release);
    if (raw->CredentialBlob && raw->CredentialBlobSize <= password_limit)
        result.assign(reinterpret_cast<const char*>(raw->CredentialBlob), raw->CredentialBlobSize);
#else
    if (!check_dir(secret_dir())) return std::nullopt;
    Fd fd(open(secret_path(c).c_str(), O_RDONLY | O_CLOEXEC | O_NOFOLLOW | O_NONBLOCK));
    if (fd.value < 0) {
        if (errno == ENOENT) return std::nullopt;
        throw std::runtime_error("Cannot open Linux password file");
    }
    struct stat st{};
    if (fstat(fd.value, &st) != 0 || !S_ISREG(st.st_mode) || st.st_uid != geteuid() ||
        (st.st_mode & 0777) != 0600 || st.st_size <= 0 || st.st_size > static_cast<off_t>(password_limit))
        throw std::runtime_error("Linux password file must be a current-user regular file with mode 0600");
    result.resize(password_limit + 1);
    std::size_t total = 0;
    while (total < result.size()) {
        auto n = read(fd.value, result.data() + total, result.size() - total);
        if (n < 0 && errno == EINTR) continue;
        if (n < 0) {
            wipe(result);
            throw std::runtime_error("Cannot read Linux password file");
        }
        if (n == 0) break;
        total += static_cast<std::size_t>(n);
    }
    result.resize(total);
#endif
    if (!valid_password(result)) {
        wipe(result);
        throw std::runtime_error("Stored password format is invalid; run --set-password");
    }
    return result;
}
void store_password(const Config& c, const std::string& password) {
    if (!valid_password(password)) throw std::runtime_error("Password must contain 1-1024 UTF-8 bytes without line breaks");
#ifdef _WIN32
    auto target = credential_name(c);
    auto username = wide(c.username);
    CREDENTIALW cred{};
    cred.Type = CRED_TYPE_GENERIC;
    cred.TargetName = target.data();
    cred.UserName = username.data();
    cred.CredentialBlob = reinterpret_cast<LPBYTE>(const_cast<char*>(password.data()));
    cred.CredentialBlobSize = static_cast<DWORD>(password.size());
    cred.Persist = CRED_PERSIST_LOCAL_MACHINE;
    if (!CredWriteW(&cred, 0)) throw std::runtime_error("Cannot save to Windows Credential Manager");
#else
    auto dir = secret_dir();
    if (!check_dir(dir)) {
        std::filesystem::create_directories(dir.parent_path());
        if (mkdir(dir.c_str(), 0700) != 0 && errno != EEXIST)
            throw std::runtime_error("Cannot create Linux password directory");
        if (!check_dir(dir)) throw std::runtime_error("Linux password directory disappeared");
    }
    auto path = secret_path(c);
    auto temp = (dir / ".tmp-XXXXXX").string();
    Fd fd(mkstemp(temp.data()));
    if (fd.value < 0) throw std::runtime_error("Cannot create temporary Linux password file");
    try {
        if (fchmod(fd.value, 0600) != 0) throw std::runtime_error("Cannot set Linux password file mode");
        std::size_t offset = 0;
        while (offset < password.size()) {
            auto n = write(fd.value, password.data() + offset, password.size() - offset);
            if (n < 0 && errno == EINTR) continue;
            if (n <= 0) throw std::runtime_error("Cannot write Linux password file");
            offset += static_cast<std::size_t>(n);
        }
        if (fsync(fd.value) || rename(temp.c_str(), path.c_str()))
            throw std::runtime_error("Cannot commit Linux password file");
    } catch (...) {
        unlink(temp.c_str());
        throw;
    }
#endif
}
std::string prompt_password() {
    std::string result;
#ifdef _WIN32
    auto handle = GetStdHandle(STD_INPUT_HANDLE);
    DWORD flags = 0;
    if (!GetConsoleMode(handle, &flags) || !SetConsoleMode(handle, (flags | ENABLE_LINE_INPUT | ENABLE_PROCESSED_INPUT) & ~ENABLE_ECHO_INPUT))
        throw std::runtime_error("--set-password requires an interactive console");
    std::cerr << "Campus password: " << std::flush;
    std::array<wchar_t, password_limit + 3> buffer{};
    DWORD read = 0;
    BOOL ok = ReadConsoleW(handle, buffer.data(), static_cast<DWORD>(buffer.size()), &read, nullptr);
    const bool full_line = read > 0 && buffer[read - 1] == L'\n';
    const BOOL restored = SetConsoleMode(handle, flags);
    std::cerr << '\n';
    while (read && (buffer[read - 1] == L'\n' || buffer[read - 1] == L'\r')) --read;
    if (ok && full_line && restored) {
        try { result = utf8(std::wstring(buffer.data(), read)); }
        catch (...) { SecureZeroMemory(buffer.data(), sizeof(buffer)); throw; }
    }
    SecureZeroMemory(buffer.data(), sizeof(buffer));
#else
    struct termios flags{};
    if (tcgetattr(STDIN_FILENO, &flags) != 0) throw std::runtime_error("--set-password requires an interactive terminal");
    auto quiet = flags;
    quiet.c_lflag &= ~ECHO;
    if (tcsetattr(STDIN_FILENO, TCSAFLUSH, &quiet) != 0)
        throw std::runtime_error("Cannot turn off terminal echo");
    std::cerr << "Campus password: " << std::flush;
    bool ok = false;
    try { ok = static_cast<bool>(std::getline(std::cin, result)); }
    catch (...) {
        tcsetattr(STDIN_FILENO, TCSAFLUSH, &flags);
        wipe(result);
        throw;
    }
    const int restored = tcsetattr(STDIN_FILENO, TCSAFLUSH, &flags);
    std::cerr << '\n';
    if (!ok || restored != 0) wipe(result);
#endif
    if (!valid_password(result)) {
        wipe(result);
        throw std::runtime_error("Password input cancelled or invalid");
    }
    return result;
}
} // namespace szu
