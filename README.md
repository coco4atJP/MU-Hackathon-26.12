# Software RSI Factory

https://github.com/user-attachments/assets/6e5a68a3-1499-4add-924b-69b1e492f4ec

[MP4を開く（30秒・音声あり）](launch-pv/out/software-rsi-factory-launch.mp4) · [制作・クレジット](launch-pv/README.md)

**製品を直す。直し方も、次の仕事に向けて改善する。**

Software RSI Factory は、ユーザー報告やテストで見つけた問題を、複数のエージェントが修正・検証する開発基盤です。差し戻しや再発の記録をもとに、次のテスト手順や担当選びも見直します。改善案の採用は、エージェントとは別の監視・監査のもとで行います。

## 何が変わる？

- **製品の改善**：報告・テスト → Issue → 担当エージェントが修正 → 独立検証 → ローカルの統合ブランチへ。
- **工場の改善（RSI）**：差し戻し・再発 → テスト方法や担当選びの改善案 → 評価・承認 → 次の巡回へ。

ノートの下書きが消えるデモでは、最初の修正が別の下書きを上書きするため差し戻されます。初回は修正に **2試行**。同じ不具合が再発すると、最初から保存担当が引き受けて **1試行** で直します。PVはこのデモをもとにした再構成です。

## モデルをつないで動かす

Ubuntu / macOS で Rust stable、C コンパイラ、Git、Python 3.9 以上を用意します。Pi を選ぶ場合は Node.js 22.19.0 以上と npm も使います。

```sh
cargo build --locked
python3 scripts/setup-factory.py init
```

最初の質問で Enter を押すと時計のサンプルになります。既存製品を選ぶ場合は Git ルートと、製品の外に置いた独立テストを指定します。あとは Chat Completions の URL、モデル名、必要な場合は鍵ファイルの場所を入力します。Pi の欄で `install` を選ぶと固定版を導入します。

時計サンプルを既定の場所に作った場合は、次のコマンドで設定を点検し、監視・監査・工場・操作画面を起動します。

```sh
python3 scripts/setup-factory.py doctor ../clock-factory
../clock-factory/run supervised
```

[操作画面](http://127.0.0.1:8787/) で「依頼を作成・確認」を開き、例えば「小数の時間を分に換算したい」「1.5 時間が 90 分になる」と入力します。共有に同意した希望と受け入れ条件は作業担当に届き、手元用メモはローカルの受付履歴に残ります。実行時は設定したモデルへ対象ファイルや差分を送ります。外部 API では利用料が発生する場合があります。

- [API・Pi・Decision Model の導入](docs/setup.md)と[画面からの依頼](docs/operator.md)
- [常駐ワーカーの並列提案](docs/resident-swarm.md)と[変更の等級判定](docs/grades.md)。設定した Decision Model が判断を保留した時だけ、監査用 LLM を呼びます。
- [Pi 本体の改修と撤回](docs/harness-rsi.md)。実際に観測した出力形式の失敗や空回答をもとに、Pi の出力処理・再考手順を改修し、固定事例で新旧を比較します。

統合先はローカルの `factory/integration` までです。GitHub への自動マージや本番配布には接続していません。手元の一括起動は同じ OS ユーザーで動きます。[権限を分離した常駐構成](docs/cycle.md)は別途用意してください。

## オフラインデモを試す

このデモは固定ワーカーで修正・レビューを再現し、実モデルには接続しません。必要なものは Ubuntu / macOS、Rust stable、Cコンパイラ、Git、Python 3 です。

```sh
cargo build --locked
python3 examples/closed-loop/demo.py
```

[デモの詳細・ダッシュボードでの確認](docs/closed-loop-demo.md)。このサンプルは本番デプロイや汎用的な性能測定を行いません。

**実モデルで動かす場合**は、Pi や Decision Model の接続先・モデルを設定し、必要に応じて API キーなどの認証を用意します。[実モデルの接続手順](docs/setup.md)

## 詳しく見る

- **つなぐ**：[既存プロダクトへの導入](docs/integration.md) · [常駐運用・モデル接続](docs/factory-execution.md)
- **使う**：[ダッシュボードから工場に作業を依頼](docs/cycle.md#ダッシュボードから作業を依頼)
- **仕組みを読む**：[実行基盤の自己改修](docs/runtime.md) · [独立監査](docs/audit.md) · [Leanによる検証](docs/proofs.md)
- **開発に参加する**：[開発ガイド](CONTRIBUTING.md)

MU Hackathon 26.12。 [既存のSoftware RSI Factory](https://github.com/coco4atJP/software-rsi-factory/commit/50239e49faa142b0e37c2829e7aecf20437dc8d3) をもとに Rust で実装しました。
