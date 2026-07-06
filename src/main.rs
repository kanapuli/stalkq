use stalkq::err::{ProtoError, Result};

fn main() -> Result<()> {
    println!("Hello, world!");
    Err(ProtoError::NotIgnored)
}
