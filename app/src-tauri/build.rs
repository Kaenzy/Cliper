//! Hands the Google client from the git-ignored `secrets` folder to the compiler. Without that
//! file everything still builds; only the YouTube button is missing.

fn main() {
    let path = "../../secrets/google-client.json";
    println!("cargo:rerun-if-changed={path}");
    if let Ok(text) = std::fs::read_to_string(path) {
        let json: serde_json::Value = serde_json::from_str(&text).expect("google-client.json is not valid JSON");
        let get = |key: &str| json["installed"][key].as_str().unwrap_or_default().to_string();
        println!("cargo:rustc-env=GOOGLE_CLIENT_ID={}", get("client_id"));
        println!("cargo:rustc-env=GOOGLE_CLIENT_SECRET={}", get("client_secret"));
    }
    tauri_build::build();
}
