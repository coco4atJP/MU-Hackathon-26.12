# Software RSI Factory

[![Software RSI Factory — 30秒のローンチPVを再生](launch-pv/cover.svg)](launch-pv/out/software-rsi-factory-launch.mp4)

[**▶ ローンチPVを見る（30秒・音声あり）**](launch-pv/out/software-rsi-factory-launch.mp4) · [制作・クレジット](launch-pv/README.md)

**製品を直す。直し方も、次の仕事に向けて改善する。**

Software RSI Factory は、ユーザー報告やテストで見つけた問題を、複数のエージェントが修正・検証する開発基盤です。差し戻しや再発の記録をもとに、次のテスト手順や担当選びも見直します。改善案の採用は、エージェントとは別の監視・監査のもとで行います。

## 何が変わる？

- **製品の改善**：報告・テスト → Issue → 担当エージェントが修正 → 独立検証 → ローカルの統合ブランチへ。
- **工場の改善（RSI）**：差し戻し・再発 → テスト方法や担当選びの改善案 → 評価・承認 → 次の巡回へ。

ノートの下書きが消えるデモでは、最初の修正が別の下書きを上書きするため差し戻されます。初回は修正に **2試行**。同じ不具合が再発すると、最初から保存担当が引き受けて **1試行** で直します。PVはこのデモをもとにした再構成です。

## ローカルで試す

Ubuntu / macOS、Rust stable、Cコンパイラ、Git、Python 3。ビルド後はオフラインで動き、モデルのAPIキーは不要です。

```sh
cargo build --locked
python3 examples/closed-loop/demo.py
```

固定のサンプルとワーカーで、検出・差し戻し・再発時の改善を再現します。本番への自動デプロイや汎用的な性能測定ではありません。[デモの詳細・ダッシュボードでの確認](docs/closed-loop-demo.md)

## 詳しく見る

- **つなぐ**：[既存プロダクトへの導入](docs/integration.md) · [常駐運用・モデル接続](docs/factory-execution.md)
- **仕組みを読む**：[実行基盤の自己改修](docs/runtime.md) · [独立監査](docs/audit.md) · [Leanによる検証](docs/proofs.md)
- **開発に参加する**：[開発ガイド](CONTRIBUTING.md)

MU Hackathon 26.12。 [既存のSoftware RSI Factory](https://github.com/coco4atJP/software-rsi-factory/commit/50239e49faa142b0e37c2829e7aecf20437dc8d3) をもとに Rust で実装しました。
