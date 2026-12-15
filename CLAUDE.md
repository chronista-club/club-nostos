# club-nostos — AI 開発ガイド

> bracket / lifecycle / loop primitives for Rust。 atlas **νόστος** = 「変容を経た帰還」。

## 基本方針

- **丁寧さ > 速度**: 急がず、 質の高いコード・ドキュメントを残す
- **Legacy は残さない**: deprecated / 後方互換のためだけの実装は不要。 不要なコードは削除する
- **Minimum を保つ**: 必要最小限の状態を維持する。 過剰な抽象化を避ける

## 現状 — core + graph substrate 実装済み (2-crate)

ADR-0001 が 5 axes を framing。 A/B/C/D 実装済み:
ADR-0002 (Outcome) / 0003 (loop driver) / 0004 (Bracket・Driver) が core (`club-nostos`)、
ADR-0005/0007 (graph substrate) + ADR-0008 + ADR-0014 (Topology / bounded Reborn) が `club-nostos-graph` crate。
5 axes 外に ADR-0006 (Voyage = 往相 + 還相 の頂点型)。
残るは Axis E (CGP integration、 別 crate 想定)。
新しい設計判断は `docs/adr/` に記録してから着手する。

## 命名規則 (chronista-club ecosystem)

`club-` prefix 命名規則に従う。 prefix は crates.io / GitHub / Finder に listed される識別子に付き、 **lib 名は bare name** (例: `nostos`)。

| Layer | Name |
|-------|------|
| creo-memories atlas | name `nostos`、 display name `Nostos Club` |
| 内部呼称 (project 通称) | `nostos` |
| GitHub repo | `chronista-club/club-nostos` |
| local checkout | `~/repos/club-nostos/` |
| crates.io package | `club-nostos` |
| Rust crate identifier (`use ...`) | `nostos` |

新規 crate を足す時は `[package].name = "club-<name>"` / `[lib].name = "<name>"` (bare、 prefix なし) とする。

## アーキテクチャ scope

- **Bracket** — `enter` / Active / `exit` の lifecycle primitive (`club-nostos`)
- **Outcome ADT** — `Done(O)` / `Reborn(I)` / `Failed(E)` の帰還三相 / **Voyage** — `OneWay` (往相) を足した頂点型
- **lifecycle ↔ loop dual view** — `drive` / `Driver`
- **graph 同型 substrate** — `club-nostos-graph` (`Node` / `Graph` / `Topology`、 再帰三軸 時間/空間/深さ)
- CGP-style component composition — 後続 (Axis E)

詳細と設計 axes は [`docs/adr/`](docs/adr/) (ADR-0001〜0014、 0010 は予約枠)。

## テスト

```bash
cargo test --workspace
cargo clippy --lib --workspace -- -D warnings
cargo fmt --all -- --check
```

## ドキュメント構造

| ディレクトリ | 用途 |
|-------------|------|
| `docs/adr/` | Architecture Decision Records |

将来 spec (What & Why) / guides (使い方) を足す時は unison precedent (`spec/` `design/` `guides/`) に揃える。 Living Documentation 原則: ドキュメントとコードは常に同期させる。

## creo-memories

- atlas: name `nostos` / display name `Nostos Club` (`atl_1Cb35Uxd7zymxS6e38hJ23`)
- 起点 memory: founding decision `mem_1Cb35YiGHG1f7UdXyyt16L` / priority advisory `mem_1Cb39WrS5tfUsaMV8yzsLR` / scaffold landing `mem_1Cb5v4CDxEovtuStmhts7u`
