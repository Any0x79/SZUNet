#ifdef _WIN32
#include <winsock2.h>
#include <ws2tcpip.h>
#include <windows.h>
#include <iphlpapi.h>
#else
#include <arpa/inet.h>
#include <ifaddrs.h>
#include <net/if.h>
#include <net/route.h>
#endif

#include "szu.hpp"
#include <openssl/crypto.h>
#include <algorithm>
#include <fstream>
#include <memory>
#include <sstream>
#include <stdexcept>

namespace szu {
namespace {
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
    std::optional<Network> selected;
    for (const auto& network : list_networks()) {
        if (network.gateway != config.gateway) continue;
        if (config.interface_id == network.id) return network;
        if (config.interface_id != "auto") continue;
        // Never guess between adapters sharing the configured gateway.
        if (selected && selected->id != network.id) return std::nullopt;
        if (!selected) selected = network;
    }
    return selected;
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
    if (c.password.empty()) return std::nullopt;
    return c.password;
}
} // namespace szu
