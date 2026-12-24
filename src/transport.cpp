#ifdef _WIN32
#include <winsock2.h>
#include <ws2tcpip.h>
#else
#include <sys/socket.h>
#endif
#include "szu.hpp"
#include <curl/curl.h>

#include <memory>
#include <stdexcept>

namespace szu {
namespace {
void append_value(std::string& out, const std::string& value) {
    constexpr char hex[] = "0123456789ABCDEF";
    for (unsigned char c : value) {
        if ((c >= 'A' && c <= 'Z') || (c >= 'a' && c <= 'z') || (c >= '0' && c <= '9') ||
            c == '-' || c == '.' || c == '_' || c == '~') {
            out += static_cast<char>(c);
        } else {
            out += '%';
            out += hex[c >> 4];
            out += hex[c & 15];
        }
    }
}
struct CleanUrl {
    std::string& data;
    bool sensitive;
    ~CleanUrl() { if (sensitive) wipe(data); }
};
size_t write_body(char* bytes, size_t size, size_t count, void* slot) noexcept {
    auto& body = *static_cast<std::string*>(slot);
    constexpr size_t cap = 64 * 1024;
    if (size && count > (cap - body.size()) / size) return 0;
    const auto n = size * count;
    try { body.append(bytes, n); }
    catch (...) { return 0; }
    return n;
}
int bind_socket(void* opaque, curl_socket_t fd, curlsocktype purpose) noexcept {
    if (purpose != CURLSOCKTYPE_IPCXN) return CURL_SOCKOPT_ERROR;
    const auto& net = *static_cast<const Network*>(opaque);
#ifdef _WIN32
    DWORD index = htonl(net.index);
    int rc = setsockopt(fd, IPPROTO_IP, IP_UNICAST_IF,
                        reinterpret_cast<const char*>(&index), sizeof(index));
#else
    int rc = setsockopt(fd, SOL_SOCKET, SO_BINDTODEVICE, net.id.c_str(),
                        static_cast<socklen_t>(net.id.size() + 1));
#endif
    return rc == 0 ? CURL_SOCKOPT_OK : CURL_SOCKOPT_ERROR;
}
int cancelled(void* opaque, curl_off_t, curl_off_t, curl_off_t, curl_off_t) noexcept {
    const auto& stop = *static_cast<const std::function<bool()>*>(opaque);
    try { return stop && stop() ? 1 : 0; }
    catch (...) { return 1; }
}
TransportError classify(CURLcode c) {
    switch (c) {
    case CURLE_OK: return TransportError::none;
    case CURLE_ABORTED_BY_CALLBACK: return TransportError::cancelled;
    case CURLE_PEER_FAILED_VERIFICATION:
    case CURLE_SSL_CONNECT_ERROR:
    case CURLE_SSL_CACERT_BADFILE:
    case CURLE_SSL_CERTPROBLEM:
    case CURLE_SSL_ISSUER_ERROR:
        return TransportError::tls;
    default: return TransportError::network;
    }
}
}

std::string with_query(const std::string& url, const Params& params) {
    std::size_t cap = url.size();
    for (const auto& p : params) cap += 2 + 3 * (p.first.size() + p.second.size());
    std::string out;
    out.reserve(cap);
    out = url;
    char separator = url.find('?') == std::string::npos ? '?' : '&';
    for (const auto& p : params) {
        out += separator;
        separator = '&';
        append_value(out, p.first);
        out += '=';
        append_value(out, p.second);
    }
    return out;
}

CurlHttp::CurlHttp(std::function<bool()> stopped, std::string user_agent)
    : stopped_(std::move(stopped)), user_agent_(std::move(user_agent)) {
    if (curl_global_init(CURL_GLOBAL_DEFAULT) != CURLE_OK) throw std::runtime_error("Cannot initialize libcurl");
}
CurlHttp::~CurlHttp() { curl_global_cleanup(); }
Reply CurlHttp::get(const Network& net, const std::string& url, const Params& params, bool sensitive) {
    if (!parse_url(url)) return {0, {}, {}, TransportError::blocked};
    return perform(net, with_query(url, params), false, sensitive);
}
bool CurlHttp::reachable(const Network& net, const std::string& url) {
    if (!parse_url(url)) return false;
    return perform(net, url, true, false).error == TransportError::none;
}
Reply CurlHttp::perform(const Network& net, std::string url, bool connect_only, bool sensitive) {
    CleanUrl clean{url, sensitive};
    if (stopped_ && stopped_()) return {0, {}, {}, TransportError::cancelled};
    if (!is_same_network(net)) return {0, {}, {}, TransportError::blocked};

    std::unique_ptr<curl_slist, decltype(&curl_slist_free_all)> headers(
        curl_slist_append(nullptr, "Cache-Control: no-cache, no-store"), curl_slist_free_all);
    std::unique_ptr<CURL, decltype(&curl_easy_cleanup)> easy(curl_easy_init(), curl_easy_cleanup);
    if (!easy || !headers) return {0, {}, {}, TransportError::network};
    auto* handle = easy.get();
    const auto source = "host!" + net.local_ip;
    Reply result;
    const auto opt = [handle](CURLoption key, auto value) {
        return curl_easy_setopt(handle, key, value) == CURLE_OK;
    };
    if (!(opt(CURLOPT_URL, url.c_str()) &&
          opt(CURLOPT_PROTOCOLS_STR, "http,https") && opt(CURLOPT_FOLLOWLOCATION, 0L) &&
          opt(CURLOPT_PROXY, "") && opt(CURLOPT_NOPROXY, "*") &&
          opt(CURLOPT_IPRESOLVE, static_cast<long>(CURL_IPRESOLVE_V4)) && opt(CURLOPT_INTERFACE, source.c_str()) &&
          opt(CURLOPT_SOCKOPTFUNCTION, bind_socket) && opt(CURLOPT_SOCKOPTDATA, &net) &&
          opt(CURLOPT_SSL_VERIFYPEER, 1L) && opt(CURLOPT_SSL_VERIFYHOST, 2L) &&
#ifdef __MINGW32__
          // A redistributed MSYS2 libcurl cannot rely on the builder's CA bundle path.
          opt(CURLOPT_SSL_OPTIONS, static_cast<long>(CURLSSLOPT_NATIVE_CA)) &&
          opt(CURLOPT_CAINFO, static_cast<const char*>(nullptr)) &&
          opt(CURLOPT_CAPATH, static_cast<const char*>(nullptr)) &&
#endif
          opt(CURLOPT_SSLVERSION, static_cast<long>(CURL_SSLVERSION_TLSv1_2)) &&
          opt(CURLOPT_CONNECTTIMEOUT_MS, 4000L) && opt(CURLOPT_TIMEOUT_MS, 10000L) &&
          opt(CURLOPT_NOSIGNAL, 1L) && opt(CURLOPT_HTTPHEADER, headers.get()) &&
          opt(CURLOPT_WRITEFUNCTION, write_body) && opt(CURLOPT_WRITEDATA, &result.body) &&
          opt(CURLOPT_CONNECT_ONLY, connect_only ? 1L : 0L) &&
          opt(CURLOPT_USERAGENT, user_agent_.c_str()) &&
          opt(CURLOPT_NOPROGRESS, 0L) && opt(CURLOPT_XFERINFODATA, &stopped_) &&
          opt(CURLOPT_XFERINFOFUNCTION, cancelled)))
        return {0, {}, {}, TransportError::network};

    result.error = classify(curl_easy_perform(handle));
    if (result.error == TransportError::none) {
        curl_easy_getinfo(handle, CURLINFO_RESPONSE_CODE, &result.status);
        char* location = nullptr;
        if (!sensitive && curl_easy_getinfo(handle, CURLINFO_REDIRECT_URL, &location) == CURLE_OK && location)
            result.location = location;
    }
    return result;
}
} // namespace szu
