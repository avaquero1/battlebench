//! The thin `arena` client for the model's box (design 4.6, 2.7): it reads the files a command needs, sends them to the
//! practice arena's Unix socket and prints the answer. Built from src/arena_client.rs alone (std only), so it carries no
//! engine, map generator or house bot code. Called as `budget` (a link to it), it asks for the phase's budget.

#[path = "../arena_client.rs"]
mod arena_client;

fn main() {
    let mut args: Vec<String> = std::env::args().collect();
    let prog = args.remove(0);
    if std::path::Path::new(&prog).file_name().is_some_and(|n| n == "budget") {
        args.insert(0, "budget".into());
    }
    if args.is_empty() {
        args.push("help".into());
    }
    let socket = arena_client::socket_of(&args);
    std::process::exit(arena_client::main_with(args, &|req| arena_client::call(&socket, req)));
}
