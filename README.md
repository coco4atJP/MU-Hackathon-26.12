# Software RSI Factory

https://github.com/user-attachments/assets/6e5a68a3-1499-4add-924b-69b1e492f4ec

[MP4を開く（30秒・音声あり）](launch-pv/out/software-rsi-factory-launch.mp4) · [制作・クレジット](launch-pv/README.md)

**製品を直す。直し方も、次の仕事に向けて改善する。**

Software RSI Factory は、ユーザー報告やテストで見つけた問題を、複数のエージェントが修正・検証する開発基盤です。差し戻しや再発の記録をもとに、次のテスト手順や担当選びも見直します。改善案の採用は、エージェントとは別の監視・監査のもとで行います。

## 何が変わる？

- **製品の改善**：報告・テスト → Issue → 担当エージェントが修正 → 独立検証 → ローカルの統合ブランチへ。
- **工場の改善（RSI）**：差し戻し・再発 → テスト方法や担当選びの改善案 → 評価・承認 → 次の巡回へ。

ノートの下書きが消えるデモでは、最初の修正が別の下書きを上書きするため差し戻されます。初回は修正に **2試行**。同じ不具合が再発すると、最初から保存担当が引き受けて **1試行** で直します。PVはこのデモをもとにした再構成です。

## オフラインデモを試す

このデモは固定ワーカーで修正・レビューを再現し、実モデルには接続しません。必要なものは Ubuntu / macOS、Rust stable、Cコンパイラ、Git、Python 3 です。

```sh
cargo build --locked
python3 examples/closed-loop/demo.py
```

[デモの詳細・ダッシュボードでの確認](docs/closed-loop-demo.md)。このサンプルは本番デプロイや汎用的な性能測定を行いません。

**実モデルで動かす場合**は、Pi や Decision Model の接続先・モデルを設定し、必要に応じて API キーなどの認証を用意します。[実モデルの接続手順](docs/factory-execution.md#モデルを切り替えて接続する)

## Factoryエージェントと話し、承認は別のタブで行う

ダッシュボード右の **ファクトリーくん** をクリックすると、ローカル専用の **Factoryエージェント** の会話ウィンドウが浮かびます（`http://127.0.0.1:8787/#dialogue` でも開けます）。背景の画面はそのまま操作でき、外側クリック・Esc・再クリックで閉じます。長期目標は折りたためる文脈カードから編集し、会話は通常の Agent と同じように積み重ねます。

確認待ちの変更は右レールの **「承認」タブ** に分かれています。内容を確認して「承認する」→確認ダイアログで「承認を渡す」と、既存の `control/approval` へ digest を渡し、次の巡回で再評価・適用されます。画面からの承認は `--control <DIR>` を明示したときだけ有効で、既定は閲覧のみです。会話の吹き出しや判断カードの中では承認を完結させません。

会話欄の「委任先」は、記録に基づくローカルの Factory か、`--agent-config <FILE>` で登録したサブエージェント（GrokBot や Muse などの橋渡し）を選べます。外部エージェントの実接続・認証情報は同梱しません。ブリッジの入出力、送信する文脈、失敗時の扱いは [対話と委任の設計](docs/dialogue.md) にあります。

## 詳しく見る

- **つなぐ**：[既存プロダクトへの導入](docs/integration.md) · [常駐運用・モデル接続](docs/factory-execution.md)
- **仕組みを読む**：[実行基盤の自己改修](docs/runtime.md) · [独立監査](docs/audit.md) · [Leanによる検証](docs/proofs.md)
- **開発に参加する**：[開発ガイド](CONTRIBUTING.md)

MU Hackathon 26.12。 [既存のSoftware RSI Factory](https://github.com/coco4atJP/software-rsi-factory/commit/50239e49faa142b0e37c2829e7aecf20437dc8d3) をもとに Rust で実装しました。
