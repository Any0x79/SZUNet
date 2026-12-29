use base64::{
    alphabet::Alphabet,
    engine::general_purpose::{GeneralPurpose, PAD},
    Engine,
};
use hmac::{Hmac, Mac};
use md5::Md5;
use serde_json::Value;
use sha1::{Digest, Sha1};
use zeroize::Zeroizing;

// Protocol-compatible encoding; see THIRD_PARTY_NOTICES.md.
fn words(s: &str) -> Vec<u32> {
    s.as_bytes()
        .chunks(4)
        .map(|c| {
            let mut b = [0; 4];
            b[..c.len()].copy_from_slice(c);
            u32::from_le_bytes(b)
        })
        .collect()
}
fn info(json: &str, token: &str) -> String {
    let mut v = Zeroizing::new(words(json));
    v.push(json.len() as u32);
    let mut k = Zeroizing::new(words(token));
    k.resize(4, 0);
    let n = v.len();
    let mut z = v[n - 1];
    let mut sum = 0u32;
    for _ in 0..6 + 52 / n {
        sum = sum.wrapping_add(0x9e3779b9);
        for p in 0..n {
            let y = v[(p + 1) % n];
            let key = k[(p & 3) ^ ((sum >> 2) & 3) as usize];
            let mix = ((z >> 5) ^ (y << 2))
                .wrapping_add(((y >> 3) ^ (z << 4)) ^ (sum ^ y))
                .wrapping_add(key ^ z);
            v[p] = v[p].wrapping_add(mix);
            z = v[p];
        }
    }
    let alpha =
        Alphabet::new("LVoJPiCN2R8G90yg+hmFHuacZ1OWMnrsSTXkYpUq/3dlbfKwv6xztjI7DeBE45QA").unwrap();
    let bytes: Vec<_> = v.iter().flat_map(|x| x.to_le_bytes()).collect();
    format!(
        "{{SRBX1}}{}",
        GeneralPurpose::new(&alpha, PAD).encode(bytes)
    )
}
pub fn srun(user: &str, pass: &str, token: &str, ip: &str, ac: &str) -> (String, String, String) {
    let mut h = Hmac::<Md5>::new_from_slice(token.as_bytes()).unwrap();
    h.update(pass.as_bytes());
    let md5 = hex::encode(h.finalize().into_bytes());
    let q = |s: &str| serde_json::to_string(s).unwrap();
    let json = Zeroizing::new(format!(
        r#"{{"username":{},"password":{},"ip":{},"acid":{},"enc_ver":"srun_bx1"}}"#,
        q(user),
        Zeroizing::new(q(pass)).as_str(),
        q(ip),
        q(ac)
    ));
    let encoded = info(&json, token);
    let mut hash = Sha1::new();
    for part in [user, &md5, ac, ip, "200", "1", &encoded] {
        hash.update(token);
        hash.update(part)
    }
    (
        format!("{{MD5}}{md5}"),
        encoded,
        hex::encode(hash.finalize()),
    )
}
pub fn object(s: &str, teaching: bool) -> Option<Value> {
    let mut text = s.trim();
    if !text.starts_with('{') {
        let (name, body) = text
            .trim_end_matches(';')
            .trim_end()
            .strip_suffix(')')?
            .split_once('(')?;
        let f = name.trim();
        if f.is_empty()
            || (teaching && f != "_")
            || !f.bytes().enumerate().all(|(i, c)| {
                c.is_ascii_alphabetic()
                    || b"_$".contains(&c)
                    || i > 0 && (c.is_ascii_digit() || c == b'.')
            })
        {
            return None;
        }
        text = body
    }
    serde_json::from_str::<Value>(text)
        .ok()
        .filter(Value::is_object)
}
pub fn field<'a>(v: &'a Value, k: &str) -> &'a str {
    v[k].as_str().unwrap_or("")
}
pub fn one(v: &Value) -> bool {
    v == 1 || v == "1" || v == true
}
pub fn rejected(v: &Value) -> bool {
    [
        "error",
        "ecode",
        "error_code",
        "res",
        "error_msg",
        "suc_msg",
        "msg",
        "message",
    ]
    .iter()
    .any(|key| {
        let s = field(v, key).to_ascii_lowercase();
        [
            "password_error",
            "invalid credentials",
            "incorrect password",
            "invalid password",
            "wrong password",
            "password incorrect",
            "invalid username or password",
            "username or password is incorrect",
            "密码错误",
            "密码不正确",
            "密码不匹配",
            "账号或密码错误",
            "账号或密码不正确",
            "账户或密码错误",
            "账户或密码不正确",
            "用户不存在",
            "账号不存在",
            "account does not exist",
            "user not found",
        ]
        .iter()
        .any(|t| s.contains(t))
    })
}
#[test]
fn fixture() {
    let (pwd, _, sum) = srun(
        "student@example.test",
        "p&测试+\"",
        "0123456789abcdef0123456789abcdef",
        "10.20.30.40",
        "1",
    );
    assert_eq!(pwd, "{MD5}2fe12b50fd2b7437cea5041b428c1356");
    assert_eq!(sum, "26e0b42b8c58cd0107b900bf0fcc55958340f2b0");
}
#[test]
fn replies() {
    assert!(rejected(
        &object(r#"_({"msg":"密码错误"});"#, true).unwrap()
    ));
    assert!(object("foo({})", true).is_none());
    assert!(object("[]", false).is_none());
}
