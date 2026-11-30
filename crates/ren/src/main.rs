#[tokio::main]
async fn main() -> anyhow::Result<()> {
    ren::cli::run().await
}
