// Coucou runs without a console window: Mochi is the whole UI.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--mcp" || a == "mcp") {
        if args.iter().any(|a| a == "--print-config") {
            println!("{}", coucou_lib::mcp_config_text());
        } else {
            coucou_lib::run_mcp_stdio();
        }
        return;
    }
    coucou_lib::run()
}
