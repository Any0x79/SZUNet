#pragma once

#include <chrono>
#include <filesystem>
#include <functional>
#include <optional>
#include <string>
#include <string_view>
#include <utility>
#include <vector>

namespace szu {
using Seconds = std::chrono::seconds;
using Params = std::vector<std::pair<std::string, std::string>>;
using Pause = std::function<bool(Seconds)>;

enum class Profile { teaching, dorm };
struct Config {
    Profile profile = Profile::teaching;
    Seconds interval{180};
    std::string username, interface_id, gateway;
    std::string ac_id = "1";
    std::string dorm_portal = "http://172.30.255.42:801/eportal/portal/login/";
    bool allow_http = false;
    std::string probe_url = "http://www.msftconnecttest.com/connecttest.txt";
    std::string user_agent = "szu-net-cli/0.1";
    int probe_status = 200;
    std::string probe_body = "Microsoft Connect Test";
};
std::vector<Config> read_config(const std::filesystem::path&,
                                std::optional<Profile> profile_override = {},
                                std::optional<Seconds> interval_override = {});
Seconds parse_interval(const std::string&);
const char* profile_name(Profile);
bool ipv4(const std::string&);
bool private_ipv4(const std::string&);

struct Url {
    std::string scheme, host, port, path, query;
    bool had_query = false;
};
std::optional<Url> parse_url(const std::string&);
bool same_portal(const std::string& location, const std::string& portal);
std::string with_query(const std::string&, const Params&);

struct Network {
    std::string id, label, local_ip, gateway;
    unsigned index = 0;
};
std::vector<Network> list_networks();
std::optional<Network> match_network(const Config&);
bool is_same_network(const Network&);
std::optional<std::string> load_password(const Config&);
void store_password(const Config&, const std::string&);
std::string prompt_password();
void wipe(std::string&);

enum class TransportError { none, network, tls, blocked, cancelled };
struct Reply {
    long status = 0;
    std::string body, location;
    TransportError error = TransportError::none;
};
class Http {
public:
    virtual ~Http() = default;
    virtual Reply get(const Network&, const std::string&, const Params& = {}, bool sensitive = false) = 0;
    virtual bool reachable(const Network&, const std::string&) = 0;
};
class CurlHttp final : public Http {
public:
    explicit CurlHttp(std::function<bool()> stopped = {}, std::string user_agent = "szu-net-cli/0.1");
    ~CurlHttp() override;
    CurlHttp(const CurlHttp&) = delete;
    CurlHttp& operator=(const CurlHttp&) = delete;
    Reply get(const Network&, const std::string&, const Params&, bool) override;
    bool reachable(const Network&, const std::string&) override;
private:
    Reply perform(const Network&, std::string, bool connect_only, bool sensitive);
    std::function<bool()> stopped_;
    std::string user_agent_;
};

Params srun_login_params(const Config&, const std::string& password,
                         const std::string& challenge, const std::string& client_ip);

enum class State {
    online, recovered, no_network, offline, probe_unavailable, http_disabled, missing_password,
    portal_unavailable, tls_error, invalid_protocol, auth_rejected, auth_paused,
    portal_accepted, accepted_no_internet, stopped
};
const char* state_message(State);
struct Result {
    State state;
    bool success() const {
        return state == State::online || state == State::recovered || state == State::portal_accepted;
    }
};
class Monitor {
public:
    using SelectNetwork = std::function<std::optional<Network>()>;
    using Password = std::function<std::optional<std::string>()>;
    Monitor(Config, Http&, SelectNetwork, Password, Pause);
    Result cycle(bool check_only);
    Result authenticate(const Network&);
    Seconds next_delay(Result);
private:
    State login(const Network&);
    Config cfg_;
    Http& http_;
    SelectNetwork select_;
    Password password_;
    Pause pause_;
    unsigned retries_ = 0;
    bool rejected_ = false;
};

enum class RunMode { monitor, once, check };
using StatusReport = std::function<void(Profile, std::string_view, bool error)>;
int run_profiles(const std::vector<Config>&, Http&, RunMode, const std::function<bool()>& stopped,
                 const StatusReport&);
} // namespace szu
