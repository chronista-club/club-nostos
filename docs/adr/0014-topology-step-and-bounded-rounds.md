# ADR-0014 — Topology の純粋 1-step 遷移と node 単位の bounded Reborn

> **Status**: `accepted` (2026-12-15、 VP Lead と wire で合意 → mako GO)
> **Date**: 2026-12-15
> **Deciders**: mito (with agy Gemini 4 Carbon / claude Opus 5.5 as conversation partners)
> **Refines**: [ADR-0007](0007-graph-design.md) (D3 / D5 / RQ2・RQ3 の single exit を部分 supersede) ・ [ADR-0008](0008-oneway-payload-and-spread.md)
> **Builds on**: [ADR-0003](0003-lifecycle-loop-dual.md) D4 (上限到達は最後の `Reborn` を返す) ・ [ADR-0013](0013-rust-to-lean.md) (実 Rust → Lean)
> **Consumer signal**: VP `vp-chains` (KDL `runs/<run_id>.kdl` 永続 FSM、 todo `mem_1Ci2rXQyxyEYBV4rpEZqZx`) ── `nostos-graph` 初の実稼働 consumer

---

## Context

`vp-chains` は Chain の各輪 (Phase) を OS 子プロセスや外部 agent として走らせ、
**1 遷移ごとに状態を KDL にアトミック保存してプロセスを跨ぐ**永続 FSM である。
これを `nostos` の上に組み直すにあたり、 現行 `nostos-graph` に 3 つの隙間がある。

1. **遷移計算が実行と同居している** ── `Graph::evaluate` の `while` 内で
   `Box<dyn Node<V>>` の駆動 (action) と routing 判定 (calculation) が混ざっている。
   永続 FSM は node を自分で走らせ、 「次はどこか」 だけを知りたい
2. **`Reborn` self-loop に上限が無い** ── `drive` 相当で無限に回る。 `vp-chains` は
   各輪に `max_rounds` を持たせ、 上限到達で捨てずに一時停止し、 人間が介入して再開したい
3. **出口が single exit** ── 本線の完了・`on_failed = "cleanup"` の別出口終端・
   リカバリ後の本線復帰を、 ダミー合流 node 無しで書けない

## Decision

### D1 — `Topology` を純データとして切り出す

`Graph<V>` から routing table と entry を **`Topology`** (generic でない純データ) に分離する。
`Graph<V>` = `Vec<Box<dyn Node<V>>>` + `Topology`。

`Topology` は node 実行を持たないので、 `dyn` node を持たない consumer
(永続 FSM / 外部プロセス駆動) が単独で組み立てて使える。

### D2 — `Topology::step` = 純粋 1-step 遷移関数

```rust
impl Topology {
    pub fn entry_cursor(&self) -> Cursor;
    pub fn enter(&self, node: NodeId) -> Cursor;
    pub fn step<V>(&self, cursor: Cursor, voyage: Voyage<V, V, V>)
        -> Result<Transition<V>, GraphError>;
}

pub enum Transition<V> {
    /// 単一 node への遷移 (Done 下流 / Failed route / ceiling 未満の Reborn)
    Next { cursor: Cursor, input: V },
    /// OneWay + Spread::Ok の fan-out (空間の再帰)
    FanOut { targets: Vec<Cursor>, payload: V },
    /// OneWay + Spread::Ng (非 exit node での消費)
    Sink,
    /// graph 終端、 または ceiling 到達による一時停止
    Halted(Voyage<V, Checkpoint<V>, V>),
}
```

「node `cursor` がこの `voyage` を出した。 次は何か」 だけを答える。

判断は値 `V` に依存しない (値は運ばれるだけ)。 そこで判断を値なしの private 関数
`route(cursor, phase: Phase) -> Result<Move, GraphError>` に閉じ、 `step` は値を載せ直す
だけの包みにする (`Phase` = `Done | Reborn | Failed | OneWay`、
`Move` = `Next(Cursor) | FanOut(Vec<Cursor>) | Sink | Halt`、 `Halt` は受けた相のまま停止)。
`route` は `dyn` も closure も持たない純粋関数で、 [ADR-0013](0013-rust-to-lean.md) の
Charon + Aeneas 抽出証明に載せている (`formal/aeneas/NostosGraphProof.lean`)。

`Graph::evaluate` は `step` を work-list で回す薄い runner になり、 in-memory 評価と
永続 FSM が **同じ routing 核**を共有する。

`FanOut` の行き先は `NodeId` ではなく入場済みの `Cursor` で返す ──
`Next` と同じく 「次に駆動するもの」 を一様に表し、 consumer が ceiling 初期化を
再実装しなくて済む。

### D3 — 出口は edge 側の `Route::Exit` で表す (single exit を supersede)

```rust
pub enum Route {
    Next(NodeId),
    Exit,
}
```

node の `done` route を `Option<Route>` にする。 `done = Some(Route::Exit)` の node を
**exit node** と呼び、 複数あってよい。 `Graph::set_exit(id)` は
`done = Some(Route::Exit)` の設定になる。

exit node での各相:

| node の出力 | exit node | 非 exit node |
|---|---|---|
| `Done(v)` | `Halted(Done(v))` | `Next(下流)` / route 無しは `DanglingDone` |
| `Failed(v)` | failed route があれば `Next`、 無ければ `Halted(Failed(v))` | 同左 |
| `OneWay(v)` | `Halted(OneWay(v))` (spread より優先) | `Spread` に従い `FanOut` / `Sink` |
| `Reborn(v)` | D4 | D4 |

ADR-0007 からの変更点は 1 つ ── exit node に failed route があれば、 exit でも
そちらへ遷移する (旧実装は exit なら failed route を無視して終端)。 これで
「`done` は `Exit` だが `failed` は `Next(recovery)`」 という非対称 routing が書ける。

`failed` route は `Option<NodeId>` のまま (`None` が既に graph 終端を意味するため、
`Route::Exit` を足しても表現力が増えない)。

### D4 — node 単位の bounded `Reborn` (第 4 相を作らない)

```rust
pub struct Cursor {
    pub node: NodeId,
    /// 1-origin の周回数。 node 入場で 1、 Reborn ごとに +1。
    pub round: u32,
    /// None = 無制限。 Some(c) は round >= c で出た Reborn を一時停止にする。
    pub ceiling: Option<u32>,
}

pub struct Checkpoint<V> {
    pub cursor: Cursor,
    pub value: V,
}

impl<V> Checkpoint<V> {
    /// round + 1 から、 ceiling を extra_rounds だけ延長して再開する。
    pub fn resume(self, extra_rounds: NonZeroU32) -> (Cursor, V);
}
```

- node ごとに `max_rounds: Option<NonZeroU32>` を設定できる。 node 入場時に
  `Cursor { round: 1, ceiling: max_rounds }`
- `Reborn(v)` を受けた時、 `round >= ceiling` なら
  `Halted(RoundTrip(Reborn(Checkpoint { cursor, value: v })))`、 そうでなければ
  `Next { round: round + 1 }`
- `max_rounds = 3` なら node は最大 3 回駆動され、 3 回目の `Reborn` で一時停止する

第 4 相 (`Paused` / `Suspended`) は作らない。 [ADR-0003](0003-lifecycle-loop-dual.md) D4
「上限到達時は最後の `Reborn(i)` を返し、 ここから再開可能を表す」 を graph に持ち上げる。
graph では 「どの node の何周目で、 どの値を持って」 止まったかが再開点なので、
`Outcome<O, I, E>` の `I` に `Checkpoint<V>` を載せ、 終端/一時停止を
`Voyage<V, Checkpoint<V>, V>` で閉じる。

**ceiling を cursor が持つ理由** ── 再開後の round 4 を静的な `max_rounds = 3` と
比べると `4 >= 3` で 1 周で再停止してしまう。 有効上限を cursor に持たせ、
`resume` で `ceiling + extra_rounds` に延長すれば、 任意延長
(`vp chain resume --rounds N`) にも、 途中の設定変更にも壊れない。

`round` / `ceiling` の加算は飽和 (`saturating_add`) で行い、 panic しない。

### D5 — `Graph` の評価と再開

```rust
impl<V> Graph<V> {
    pub fn evaluate(&self, input: V) -> Result<Voyage<V, Checkpoint<V>, V>, GraphError>;
    pub fn resume(&self, checkpoint: Checkpoint<V>, extra_rounds: NonZeroU32)
        -> Result<Voyage<V, Checkpoint<V>, V>, GraphError>;
}
```

- 最初の `Halted` で評価を止める (exit short-circuit と同じ)。 `FanOut` で積まれた
  未処理の枝はその時点で破棄される
- work-list が尽きて `Halted` に至らなければ `ExitUnreached` (従来どおり)

`impl Node<V> for Graph<V>` は `Voyage<V, V, V>` を返すため、 一時停止
`Reborn(Checkpoint)` を `Reborn(checkpoint.value)` に畳む。 外側 graph はこれを
self-loop として内側 graph を entry から再駆動する ── cursor (どの node の何周目か) は
入れ子の境界で失われる (Open Questions 2)。

## Consequences

### Positive

- in-memory `Graph::evaluate` と永続 FSM (`vp-chains`) が同じ routing 核を共有する
- routing 核が `dyn` 無しの純粋関数になり、 Lean 抽出証明の対象にできる
- 一時停止と再開が第 4 相無しで型に閉じる ── `Outcome` の三相が保たれる
- 複数出口・非対称 routing がダミー node 無しで書ける

### Negative

- `Graph::evaluate` の戻り値型が `Voyage<V, V, V>` から `Voyage<V, Checkpoint<V>, V>` に
  変わる (breaking)。 `club-nostos-graph` は未公開・consumer ゼロのため影響は最小
- exit node の failed route の扱いが変わる (D3)

### Neutral

- `FanOut` が `Vec` を返すため `step` は `alloc` を使う (crate は既に `alloc` 依存)

## Open Questions (後続)

1. **入れ子 graph の一時停止** ── 内側の `Checkpoint` を外側の `Checkpoint` に
   入れ子で運ぶか (`Checkpoint` の再帰化)。 実需が出るまで D5 の畳み込みで足りる
2. **fan-out 中の一時停止** ── 他の枝を破棄せず、 複数 checkpoint を返すか

## Status log

- 2026-12-15: VP Lead (`agent@vantage-point`) と wire で `Cursor` / `Checkpoint` /
  `Transition` / `Route` の型を合意 (thread `01a277ef-3c09-7089-a6d1-48de4190b913`)。
  mako GO で accepted。 `FanOut` の行き先を `Vec<NodeId>` から `Vec<Cursor>` に寄せた (D2)。
- 2026-12-23: 旧 OQ1 を解決。 判断を値なしの `route` に切り出し (D2)、 D3 の表と D4 の
  ceiling 算術を Lean で証明 (14 定理 + 7 通りの mutation test)。 Lean 4.36 の do 記法が
  `Voyage<V, V, V>` を分解できないこと、 Aeneas が closure / iterator / `Option::eq` /
  `NonZeroU32` を公理として扱うことが切り出しの理由。
