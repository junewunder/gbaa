//! `gbaa-solver-relay SOCKET CMD...`: run CMD, and carry what it sends to
//! 127.0.0.1:3128 to the Unix socket SOCKET. A solver's box has no network
//! of its own (src/bench/solver.rs); this is the inside end of its one way
//! out.
use std::{
    env, io,
    net::{Shutdown, TcpListener},
    os::unix::net::UnixStream,
    process::{Command, ExitCode},
    thread,
};

fn main() -> io::Result<ExitCode> {
    let args: Vec<_> = env::args_os().skip(1).collect();
    let [socket, command, rest @ ..] = &args[..] else {
        eprintln!("usage: gbaa-solver-relay SOCKET CMD...");
        return Ok(ExitCode::FAILURE);
    };
    let (listener, socket) = (TcpListener::bind("127.0.0.1:3128")?, socket.clone());
    thread::spawn(move || {
        for inside in listener.incoming().flatten() {
            let Ok(outside) = UnixStream::connect(&socket) else {
                continue;
            };
            let (Ok(from), Ok(to)) = (outside.try_clone(), inside.try_clone()) else {
                continue;
            };
            thread::spawn(move || {
                let _ = io::copy(&mut &inside, &mut &outside);
                let _ = outside.shutdown(Shutdown::Write);
            });
            thread::spawn(move || {
                let _ = io::copy(&mut &from, &mut &to);
                let _ = to.shutdown(Shutdown::Write);
            });
        }
    });
    let code = Command::new(command).args(rest).status()?.code();
    Ok(ExitCode::from(code.map_or(1, |code| code as u8)))
}
