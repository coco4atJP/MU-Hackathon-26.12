# MU Hackathon 26.12

- 開発言語は Rust（edition 2024）。テーマ、アプリの形、フレームワークは未定です。依頼されていない段階で導入しないでください。
- 依頼の範囲で変更し、他のメンバーの作業を上書きしないでください。新しい依存を追加する場合は、必要な理由をPRに書いてください。
- APIキー、認証情報、個人データをコミットしないでください。
- Rustを変更したら、以下を実行してください。未実行のチェックは、通ったとは書かずに明示してください。

```sh
cargo fmt --all -- --check
cargo clippy --locked --all-targets -- -D warnings
cargo build --locked
cargo test --locked
```

チーム共通のスキルは [`.agents/skills/`](.agents/skills/) に置きます。
