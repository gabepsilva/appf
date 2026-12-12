use std::process::Command;

use serde_json::Value;

const MODE: &str = "APPF_DB_TEST_PRINT";

pub struct Printed {
    pub stdout: String,
    pub stderr: String,
}

impl Printed {
    pub fn json(&self) -> Value {
        let start = self.stdout.find('{').expect("a JSON object");
        let end = self.stdout.rfind('}').expect("a JSON object");
        serde_json::from_str(&self.stdout[start..=end]).expect("json")
    }
}

pub fn json_wanted() -> Option<bool> {
    std::env::var(MODE).ok().map(|mode| mode == "json")
}

pub fn run_again(test: &str, json: bool) -> Printed {
    let output = Command::new(std::env::current_exe().expect("the test binary"))
        .args([test, "--exact", "--nocapture"])
        .env(MODE, if json { "json" } else { "text" })
        .output()
        .expect("the test binary runs");
    let stdout = String::from_utf8(output.stdout).expect("text");
    let stderr = String::from_utf8(output.stderr).expect("text");
    assert!(output.status.success(), "{stdout}{stderr}");
    assert!(stdout.contains("1 passed"), "{test} did not run: {stdout}");
    Printed { stdout, stderr }
}
