# Software RSI Factory · MU Hackathon 26.12

動いている製品へのフィードバックで製品を改善し、開発工程の失敗からは **工場の改善方法そのもの** を改善する。ハッカソン版は [Software RSI Factory の既存実装](https://github.com/coco4atJP/software-rsi-factory/commit/50239e49faa142b0e37c2829e7aecf20437dc8d3) を Rust 2024 に移植したものです。

## 掲示板から仕事を取り、工場そのものを改修する

Swarm の中でテスト部署が問題を見つけ、開発担当が [掲示板](docs/board.md) から Issue を引き受けます。フィードバック部署が差し戻しや再発を次の改善に使います。監視と独立監査は Swarm の外で動作します。

```mermaid
flowchart TD
    subgraph Swarm
        T[テスト部署] --> B[Issue 掲示板]
        B --> D[開発担当]
        D --> V[テストとレビュー]
        V --> F[フィードバック部署]
        F --> R[ツール・実行手順・組織の改修案]
        F --> B
    end
    A[独立監査] --> M[高速監視]
    M --> G[採用判定]
    H[管理者] --> G
    R --> G
    V --> G
    G --> P[製品の統合ブランチ]
    P --> T
    G --> S[検証済みの部署と Rust 関数]
    S --> B
    S --> T
```

Linux または macOS で Rust stable、C コンパイラ、Python 3、Git、Node.js 22.2 以降を使います。

```sh
rustup target add wasm32-unknown-unknown
cargo build --locked
python3 examples/closed-loop/evolution.py
```

[デモと実運用の設定](docs/source.md)では、ノートの下書き消失をきっかけに [部署を再編](docs/topology.md) し、仕事の選び方を決める Rust ソースを再コンパイルします。固定候補と模擬承認を使い、再発時の修正、監査停止、コードの撤回まで実行します。API キーは不要です。

[独立監査](docs/audit.md)では監視と監査を別プロセスで運用します。監査規則を変更対象から外し、権限と承認の性質を [Lean で検証](docs/proofs.md) します。

## 新しい検査ツールを作り、Pi と Decision Model を呼び分ける

[実行基盤の自己改修](docs/runtime.md)では、差し戻された修正と採用された修正から、モデルなしで JSON の検査関数を生成できます。モデルを接続すると、製品ファイルの巡回、提案担当の選択、テスト前とレビュー後の差分検査を行う Rust モジュールを設計できます。実行には管理者が内容を確認した版ごとの許可が必要です。

```sh
python3 tests/runtime-cycle-smoke.py Runtime.test_synthesize_from_real_contrast_without_model_or_proposal
python3 examples/closed-loop/runtime_tools.py
```

2 行目では模擬モデル、模擬 Pi と実際の Git、Rust、Wasm を使います。元の検出器を外して再発を検出し、追加検査での差し戻しから Pi への切り替え、統合、撤回までを確認します。[実際の Pi CLI と判定モデルの設定](docs/runtime-adapters.md)も用意しています。

## 基本の自己改善を一周させる

Rust stable、C コンパイラ、Git、Python 3 があれば、モデルの API キーなしで試せます。

```sh
cargo build --locked
python3 examples/closed-loop/demo.py --keep local-runs/notes
target/debug/factory --db local-runs/notes/factory.sqlite3 cycle-status
target/debug/factory --db local-runs/notes/factory.sqlite3 dashboard
```

ノートの下書き消失を自動で検出し、レビューで最初の修正を差し戻します。独立した検証を通った修正だけを一時製品の Git ブランチに統合します。探索頻度と担当選択が変わり、再発時は最初から保存担当が修正します。[ダッシュボード](http://127.0.0.1:8787/)の「改善サイクル」で実績を確認できます。再実行時は新しい保存先を選ぶか、`--keep` を省略してください。

- [オフラインデモと検証範囲](docs/closed-loop-demo.md) — 固定ワーカーと実際の Rust・SQLite・Git を使用
- [既存製品での常駐実行](docs/cycle.md) — `factory cycle`、独立した監視、再起動、承認、ロールバック
- [テスト手順の自動生成](docs/strategy-model.md) と [修正・レビューのモデル接続](docs/delivery-model.md) — 明示設定した場合だけ利用

## 分類だけを試す

動作確認の対象は **Ubuntu 24.04（x86_64）** と **macOS 15（Apple Silicon）** です。Macではローカルでソースからビルドして起動します。VMでの `systemd` 常駐・認証プロキシの運用と、GitHub Releases向けのビルド済み配布物は、引き続きLinux向けです。

Rust stable と C コンパイラ（同梱 SQLite のビルド用）が必要です。以下の分類デモの実行には Python やモデルの API キーは要りません。

```sh
cargo run --locked -- demo
```

一時DBだけを使い、既存の症状分類では束ねられない二つのタイムアウトを見つけます。独立した固定の評価ケースで候補を比較し、承認を模擬して切り替え、最後に戻します。実データや既存のDBは変更しません。

## 報告窓口から Issue まで

別々のターミナルで、同じ作業ディレクトリから起動します。

```sh
mkdir -p local-runs
cargo run --locked -- serve --runs local-runs
cargo run --locked -- feedback-demo
cargo run --locked -- dashboard
```

- [製品デモ](http://127.0.0.1:8790/)で保存・書き出しの困りごとを選んで送ります。
- [ダッシュボード](http://127.0.0.1:8787/)で稼働、分類待ち、Swarmのボード取り込み、Dreamingを確認できます。画面を更新すると分類待ち候補と根拠IDが見えます（50件ずつ）。RSI欄の固定リプレイは実データと混ざりません。
- 既存サイトに埋め込むブラウザSDKとサーバー受け口は [観測キットの導入手順](docs/integration.md)、専用VMでの常駐は [運用ガイド](docs/vm.md) を参照。報告デモ・詳細画面はループバック限定です。別端末で見る集計画面は、Tailscale Serve など管理者が設定した認証プロキシに限ります。

- [エージェントテスター](docs/agent-tester.md) は隔離したサンプル画面を操作し、人の報告とは別の調査キューに結果を返します。
- テスターは報告デモの「短時間収録」から、ローカルデモで、選んだテストタブと任意のマイクを確認できます。認証済みのテスター画面では、一時受付からIssue候補までを接続できます。詳細は [テスター収録の範囲と保存期間](docs/tester-capture.md)。

## Factoryエージェントと話し、承認は別のタブで行う

ダッシュボード右の **ファクトリーくん** をクリックすると、ローカル専用の **Factoryエージェント** の会話ウィンドウが浮かびます（`http://127.0.0.1:8787/#dialogue` でも開けます）。背景の画面はそのまま操作でき、外側クリック・Esc・再クリックで閉じます。長期目標は折りたためる文脈カードから編集し、会話は通常の Agent と同じように積み重ねます。

確認待ちの変更は右レールの **「承認」タブ** に分かれています。内容を確認して「承認する」→確認ダイアログで「承認を渡す」と、既存の `control/approval` へ digest を渡し、次の巡回で再評価・適用されます。画面からの承認は `--control <DIR>` を明示したときだけ有効で、既定は閲覧のみです。会話の吹き出しや判断カードの中では承認を完結させません。

会話欄の「委任先」は、記録に基づくローカルの Factory か、`--agent-config <FILE>` で登録したサブエージェント（GrokBot や Muse などの橋渡し）を選べます。外部エージェントの実接続・認証情報は同梱しません。ブリッジの入出力、送信する文脈、失敗時の扱いは [対話と委任の設計](docs/dialogue.md) にあります。

## 製品ループと工場ループ

| 工程 | この版で動くこと |
| --- | --- |
| 収集・Issue | JSONLまたは報告窓口。イベントの重複を排除し、根拠付きのローカル候補を作成。操作シグナルは製品の不具合と区別 |
| 分類 | 難易度・脅威度・重要度を別々に扱うRustの `DecisionModel`。根拠不足は未判定。明示設定した場合だけ、System OneモデルでIssue一覧の助言表示または `serve` の受信箱トリアージを実行 |
| Swarm・マージ | `cycle` では実装担当の交代、独立テスト、任意のレビュー、監視承認後にローカルの専用ブランチを更新。外部 Harness のボード取り込みも利用可能 |
| リリース | マージとは別に、同一リビジョン・スモークテスト・戻し先・承認を確認する判定のみ |
| 監査・RSI | `factory-monitor` が稼働許可と採否を管理。独立した `factory-auditor` が台帳を監査。探索頻度、操作列、担当順、部署構成、採点関数を評価し採用・撤回。Dreaming の合成実験は製品報告と分離 |

```sh
cargo run --locked -- collect < fixtures/example.jsonl
cargo run --locked -- report
cargo run --locked -- evaluate
cargo run --locked -- promote --approve
cargo run --locked -- rollback
cargo run --locked -- dream --limit 3
cargo run --locked -- issues
```

`collect` は `event_id`、`source`、`area`、`code` の記号だけを受け付けます。入力履歴、個人情報、生ログは送らないでください。既存の Python 版 SQLite は直接開かず、この版の新しいDBを使います。

### オプトインのディシジョンモデル

通常の `issues` と `serve` はオフラインです。必要なときだけ、System One 形式の
実モデルによる分類を Issue一覧の `advisory` に追加でき、`serve` に同じ設定を渡すと
受信箱のキュー状態を更新できます。[設定と入出力の境界](docs/decision-model.md)

### Swarm Harness

```sh
cargo run --locked -- swarm-plan --harness ../swarm-harness/swarm-run.mjs --repo . --task "Review tests"
cargo run --locked -- swarm-import /path/to/run-id/board.jsonl
cargo run --locked -- board --run run-id
cargo run --locked -- board --source-log /path/to/run-id/board.jsonl --follow
```

`swarm-plan` のみ Node.js と別途取得した信頼済み Harness が必要です。実モデルは起動しません。`check-merge` と `check-release` は標準入力のJSONから可否を返すだけで、GitHubや配布先への操作は行いません。監視と製品統合には別の `cycle` 経路を使います。任意の工場コードの自動採用や本番への自動配布は行いません。設計は [設計メモ](docs/design.md)、比較対象は [先行事例](docs/prior-art.md) を参照。

## 検証

チームでの作業分担とPRの出し方は [開発ガイド](CONTRIBUTING.md) を参照。

```sh
cargo fmt --all -- --check
cargo clippy --locked --all-targets -- -D warnings
cargo build --locked
cargo test --locked
node --test tests/*.test.mjs
node tests/observation-smoke.mjs
bash tests/pilot-service-smoke.sh "$PWD/target/debug/factory"
python3 tests/release-workflow-smoke.py
python3 tests/monitor-smoke.py "$PWD/target/debug/factory-monitor"
python3 tests/cycle-smoke.py
python3 tests/cycle-models-smoke.py
python3 tests/cycle-service-smoke.py
python3 tests/delivery-model-smoke.py
python3 tests/strategy-model-smoke.py
python3 tests/strategy-cycle-smoke.py "$PWD/target/debug/factory"
python3 examples/closed-loop/demo.py
```

上記は両OSのCIで実行します。スモークテストには Git、Node.js、Python 3、`jq`、`shasum` が必要です。認証プロキシの HTTP 境界テストも両OSで実行します。

## 報告から修正・検証・マージまで

`cargo run --locked -- swarm-demo` で、報告を起点に差し戻しと修正を経て一時Gitリポジトリへマージする縦切りを確認できます。[実行・監査・リリース](docs/factory-execution.md)

`pilot-serve` は固定サンプルを自動で拾い、検証・ローカルマージ・時間枠ごとのステージングまで実行します。GitHub Actions では、**Build Factory release candidate** と所有者専用の **Publish tested Factory release** を分け、 Factory 自体の検証済みバイナリを GitHub Releases に配布する別経路です。[ローカル実行と公開の手順](docs/factory-execution.md)

実モデルの接続、疎通確認、サンプルの検証配布は [モデルを切り替えて接続する](docs/factory-execution.md#モデルを切り替えて接続する) を参照してください。
