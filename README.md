# MU Hackathon 26.12

2026年12月のハッカソン用リポジトリです。使用言語は Rust。制作テーマとアプリの構成は未定です。

## 開発

[Rust stable](https://www.rust-lang.org/tools/install) をインストールしてから、リポジトリのルートで実行します。

```sh
cargo build --locked
cargo test --locked
```

PRの前に次を実行します。共通のチェックとして GitHub Actions でも実行します。

```sh
cargo fmt --all -- --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
```

## チームで決めること

- 誰のどんな困りごとを解くか
- 発表で実演する一番小さい体験は何か
- 何を担当し、何を今回は作らないか

作業はブランチに分け、PRには変更内容と動作確認の結果を書きます。APIキーなどはコミットせず、必要になった時点で共有方法を決めます。
