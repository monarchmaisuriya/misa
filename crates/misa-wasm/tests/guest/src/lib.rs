wit_bindgen::generate!({ world: "plugin", path: "../../wit" });

use misa::plugin::host;

struct TestPlugin;

impl Guest for TestPlugin {
    fn call_tool(name: String, input: String) -> Result<String, String> {
        match name.as_str() {
            "echo" => {
                host::log("echo called");
                let answer = host::call_misa("search", &input)?;
                Ok(format!("misa said: {answer}"))
            }
            "not-allowed" => host::call_misa("timeline", "{}"),
            "fail" => Err("the tool failed on purpose".to_string()),
            "panic" => panic!("the test plugin panicked on purpose"),
            "loop" => loop {
                std::hint::black_box(0u64);
            },
            "sleep" => {
                std::thread::sleep(std::time::Duration::from_secs(30));
                Ok("woke".to_string())
            }
            "alloc" => {
                let mut held: Vec<Vec<u8>> = Vec::new();
                loop {
                    held.push(vec![1u8; 1 << 20]);
                }
            }
            "read-file" => std::fs::read_to_string("/etc/hosts").map_err(|e| e.to_string()),
            "env" => Ok(std::env::vars().count().to_string()),
            "big" => Ok("x".repeat(2 << 20)),
            other => Err(format!("unknown tool {other}")),
        }
    }
}

export!(TestPlugin);
