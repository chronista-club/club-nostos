//! [`Topology`] ── routing table の純データと、 純粋 1-step 遷移 [`Topology::step`]。
//!
//! node の実行 (`Box<dyn Node<V>>`) を持たない。 「node `cursor` がこの `Voyage` を
//! 出した、 次は何か」 だけを答える。 in-memory の [`Graph`](crate::Graph) と、
//! node を自分で走らせる永続 FSM が同じ routing 核を共有する (ADR-0014)。

use alloc::vec::Vec;
use core::num::NonZeroU32;
use nostos::{Outcome, Voyage};

/// graph 内の node を指す id (= node 配列の index)。
pub type NodeId = usize;

/// `OneWay` を出した node の拡散 policy (ADR-0008)。
///
/// `Voyage::OneWay(payload)` を受けた評価器が、 その payload を graph 構造へ
/// さらに伝播させるか否かを決める。 payload は core (`Voyage`) の責務、
/// 伝播 (spread) は graph topology の責務 ── 本型がその境界。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Spread {
    /// fan-out ── payload を全近傍 node へ broadcast (空間の再帰)。
    Ok,
    /// sink ── その node で消費、 伝播しない。
    Ng,
}

/// `Done` の行き先 (ADR-0014 D3)。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Route {
    /// 下流 node へ。
    Next(NodeId),
    /// graph の出口。 `done` が `Exit` の node を exit node と呼ぶ。
    Exit,
}

/// graph の構造的エラー (graph 構築の不整合を表す)。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GraphError {
    /// 非 exit node が `Done` を出したが、 下流への route が無い。
    DanglingDone(NodeId),
    /// work-list が尽きたが終端に到達しなかった
    /// (例: 非 exit node が `OneWay` の sink で終わった)。
    ExitUnreached,
}

/// 駆動中の node と、 その node での周回状態 (ADR-0014 D4)。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cursor {
    /// 駆動する node。
    pub node: NodeId,
    /// 1-origin の周回数。 node 入場で 1、 `Reborn` ごとに +1。
    pub round: u32,
    /// 有効上限。 `None` は無制限、 `Some(c)` は `round >= c` で出た `Reborn` を
    /// 一時停止にする。
    pub ceiling: Option<u32>,
}

/// ceiling 到達で一時停止した地点 ── どの node の何周目で、 どの値を持って止まったか。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Checkpoint<V> {
    /// 停止した cursor。
    pub cursor: Cursor,
    /// 停止時に node が出した `Reborn` の値 (= 次の周の入力)。
    pub value: V,
}

impl<V> Checkpoint<V> {
    /// `round + 1` から、 ceiling を `extra_rounds` だけ延長して再開する。
    ///
    /// 返る `Cursor` と値で停止した node を駆動すれば続きの周になる。
    /// 加算は飽和し、 panic しない。
    pub fn resume(self, extra_rounds: NonZeroU32) -> (Cursor, V) {
        (self.cursor.resumed(extra_rounds.get()), self.value)
    }
}

impl Cursor {
    /// [`Checkpoint::resume`] の算術 ── `round + 1`、 ceiling を `extra_rounds` 延長。
    ///
    /// `NonZeroU32` を剥がした `u32` で受け、 Lean 抽出証明の対象にする (formal/aeneas)。
    // `Option::map` + closure は Aeneas が公理として扱うため match で書く。
    #[allow(clippy::manual_map)]
    fn resumed(self, extra_rounds: u32) -> Cursor {
        Cursor {
            node: self.node,
            round: self.round.saturating_add(1),
            ceiling: match self.ceiling {
                Some(c) => Some(c.saturating_add(extra_rounds)),
                None => None,
            },
        }
    }
}

/// [`Topology::step`] の結果 ── 次に何をするか。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Transition<V> {
    /// 単一 node を `input` で駆動する
    /// (Done 下流 / Failed route / ceiling 未満の Reborn)。
    Next {
        /// 次に駆動する cursor。
        cursor: Cursor,
        /// その入力。
        input: V,
    },
    /// `OneWay` + [`Spread::Ok`] の fan-out ── 各 target を `payload` で駆動する。
    FanOut {
        /// 入場済みの行き先。
        targets: Vec<Cursor>,
        /// 全 target に渡す payload。
        payload: V,
    },
    /// `OneWay` + [`Spread::Ng`] ── 非 exit node で消費され、 何も続かない。
    Sink,
    /// graph 終端 (`Done` / `Failed` / `OneWay`)、 または ceiling 到達による
    /// 一時停止 (`Reborn(Checkpoint)`)。
    Halted(Voyage<V, Checkpoint<V>, V>),
}

/// node が出した [`Voyage`] の相 ── 値を剥がしたもの。
///
/// 遷移の判断は値に依存しない (値は運ばれるだけ)。 判断を値なしの
/// [`Topology::route`] に閉じ、 Lean 抽出証明の対象にする (formal/aeneas)。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    Done,
    Reborn,
    Failed,
    OneWay,
}

/// [`Topology::route`] の結果 ── [`Transition`] から値を剥がしたもの。
#[derive(Debug, Clone, PartialEq, Eq)]
enum Move {
    /// 単一 node へ。
    Next(Cursor),
    /// 全近傍へ。
    FanOut(Vec<Cursor>),
    /// 消費される。
    Sink,
    /// 受けた相のまま停止する (終端、 または Reborn の一時停止)。
    Halt,
}

/// node ごとの routing 設定。
#[derive(Debug, Clone)]
struct Routing {
    /// `Done` の行き先。 `None` で `Done` を出すと [`GraphError::DanglingDone`]。
    done: Option<Route>,
    /// `Failed` の行き先。 無ければ graph 全体が `Failed` で終端する。
    failed: Option<NodeId>,
    /// `OneWay` の拡散 policy。
    spread: Spread,
    /// [`Spread::Ok`] での fan-out 先。
    neighbors: Vec<NodeId>,
    /// node 入場時の ceiling。 `NonZeroU32` は setter で剥がして持つ。
    max_rounds: Option<u32>,
}

/// graph の routing table と entry ── node 実行を持たない純データ。
///
/// # Examples
///
/// node を自分で駆動する consumer (永続 FSM など) は `Topology` だけを組み、
/// 1 遷移ずつ [`step`](Topology::step) を呼ぶ。
///
/// ```
/// use nostos::{Outcome, Voyage};
/// use nostos_graph::{Topology, Transition};
///
/// let mut t = Topology::new();
/// let a = t.add_node();
/// let b = t.add_node();
/// t.route_done(a, b);
/// t.set_exit(b);
/// t.set_entry(a);
///
/// let start = t.entry_cursor();
/// // a を外で駆動したら Done(1) が出た。
/// let next = t.step(start, Voyage::<i32, i32, i32>::RoundTrip(Outcome::Done(1)));
/// assert_eq!(next, Ok(Transition::Next { cursor: t.enter(b), input: 1 }));
/// ```
#[derive(Debug, Clone, Default)]
pub struct Topology {
    routes: Vec<Routing>,
    entry: NodeId,
}

impl Topology {
    /// 空の topology を作る。
    pub fn new() -> Self {
        Topology {
            routes: Vec::new(),
            entry: 0,
        }
    }

    /// node を追加し、 その [`NodeId`] を返す。
    pub fn add_node(&mut self) -> NodeId {
        let id = self.routes.len();
        self.routes.push(Routing {
            done: None,
            failed: None,
            spread: Spread::Ng,
            neighbors: Vec::new(),
            max_rounds: None,
        });
        id
    }

    /// node 数。
    pub fn len(&self) -> usize {
        self.routes.len()
    }

    /// node が 1 つも無いか。
    pub fn is_empty(&self) -> bool {
        self.routes.is_empty()
    }

    /// `from` node が `Done` を出した時の行き先を `to` に設定する。
    pub fn route_done(&mut self, from: NodeId, to: NodeId) {
        self.routes[from].done = Some(Route::Next(to));
    }

    /// `id` を exit node にする (`done` = [`Route::Exit`])。 複数あってよい。
    pub fn set_exit(&mut self, id: NodeId) {
        self.routes[id].done = Some(Route::Exit);
    }

    /// `from` node が `Failed` を出した時の行き先を `to` に設定する。
    pub fn route_failed(&mut self, from: NodeId, to: NodeId) {
        self.routes[from].failed = Some(to);
    }

    /// `node` が `OneWay` を出した時の拡散 policy を設定する (既定は [`Spread::Ng`])。
    pub fn set_spread(&mut self, node: NodeId, spread: Spread) {
        self.routes[node].spread = spread;
    }

    /// `from` node の [`Spread::Ok`] fan-out 先に `to` を追加する。
    pub fn add_neighbor(&mut self, from: NodeId, to: NodeId) {
        self.routes[from].neighbors.push(to);
    }

    /// `node` の周回上限を設定する。 `max_rounds` 回目の `Reborn` で一時停止する。
    pub fn set_max_rounds(&mut self, node: NodeId, max_rounds: NonZeroU32) {
        self.routes[node].max_rounds = Some(max_rounds.get());
    }

    /// entry node (評価の起点) を設定する。
    pub fn set_entry(&mut self, id: NodeId) {
        self.entry = id;
    }

    /// entry node への入場 cursor。
    pub fn entry_cursor(&self) -> Cursor {
        self.enter(self.entry)
    }

    /// `node` への入場 cursor ── round 1、 ceiling は node の `max_rounds`。
    pub fn enter(&self, node: NodeId) -> Cursor {
        Cursor {
            node,
            round: 1,
            ceiling: self.routes[node].max_rounds,
        }
    }

    /// node `cursor` が `voyage` を出した時の次の遷移 (ADR-0014 D2-D4)。
    pub fn step<V>(
        &self,
        cursor: Cursor,
        voyage: Voyage<V, V, V>,
    ) -> Result<Transition<V>, GraphError> {
        let (phase, value) = match voyage {
            Voyage::RoundTrip(Outcome::Done(v)) => (Phase::Done, v),
            Voyage::RoundTrip(Outcome::Reborn(v)) => (Phase::Reborn, v),
            Voyage::RoundTrip(Outcome::Failed(v)) => (Phase::Failed, v),
            Voyage::OneWay(v) => (Phase::OneWay, v),
        };
        Ok(match self.route(cursor, phase)? {
            Move::Next(cursor) => Transition::Next {
                cursor,
                input: value,
            },
            Move::FanOut(targets) => Transition::FanOut {
                targets,
                payload: value,
            },
            Move::Sink => Transition::Sink,
            Move::Halt => Transition::Halted(match phase {
                Phase::Done => Voyage::RoundTrip(Outcome::Done(value)),
                // 第 4 相を作らず Reborn(Checkpoint) で一時停止 (D4)。
                Phase::Reborn => Voyage::RoundTrip(Outcome::Reborn(Checkpoint { cursor, value })),
                Phase::Failed => Voyage::RoundTrip(Outcome::Failed(value)),
                Phase::OneWay => Voyage::OneWay(value),
            }),
        })
    }

    /// 遷移の判断 ── node `cursor` が `phase` を出した時、 次にどう動くか。
    ///
    /// Lean 抽出 (formal/aeneas) のため closure / iterator / `Option::eq` を避けて書く。
    fn route(&self, cursor: Cursor, phase: Phase) -> Result<Move, GraphError> {
        let routing = &self.routes[cursor.node];
        Ok(match phase {
            Phase::Done => match routing.done {
                Some(Route::Next(target)) => Move::Next(self.enter(target)),
                Some(Route::Exit) => Move::Halt,
                None => return Err(GraphError::DanglingDone(cursor.node)),
            },
            Phase::Reborn => match cursor.ceiling {
                // ceiling 到達 ── 一時停止 (D4)。
                Some(ceiling) if cursor.round >= ceiling => Move::Halt,
                // self-loop ── 時間の再帰 (ADR-0005 D5)。
                _ => Move::Next(Cursor {
                    node: cursor.node,
                    round: cursor.round.saturating_add(1),
                    ceiling: cursor.ceiling,
                }),
            },
            Phase::Failed => match routing.failed {
                Some(target) => Move::Next(self.enter(target)),
                // route が無ければ graph 全体が Failed で終端。
                None => Move::Halt,
            },
            // exit node の OneWay は spread より優先して graph の出力。
            Phase::OneWay => match (&routing.done, routing.spread) {
                (Some(Route::Exit), _) => Move::Halt,
                // fan-out ── payload を全近傍へ broadcast (空間の再帰)。
                (_, Spread::Ok) => Move::FanOut(self.fan_out(&routing.neighbors)),
                // sink ── payload は消費され、 伝播しない。
                (_, Spread::Ng) => Move::Sink,
            },
        })
    }

    /// fan-out 先それぞれへの入場 cursor。
    fn fan_out(&self, neighbors: &[NodeId]) -> Vec<Cursor> {
        let mut targets = Vec::with_capacity(neighbors.len());
        let mut i = 0;
        while i < neighbors.len() {
            targets.push(self.enter(neighbors[i]));
            i += 1;
        }
        targets
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    type V = Voyage<i32, i32, i32>;

    fn done(v: i32) -> V {
        Voyage::RoundTrip(Outcome::Done(v))
    }
    fn reborn(v: i32) -> V {
        Voyage::RoundTrip(Outcome::Reborn(v))
    }
    fn failed(v: i32) -> V {
        Voyage::RoundTrip(Outcome::Failed(v))
    }
    fn nz(n: u32) -> NonZeroU32 {
        NonZeroU32::new(n).unwrap()
    }
    fn at(node: NodeId, round: u32, ceiling: Option<u32>) -> Cursor {
        Cursor {
            node,
            round,
            ceiling,
        }
    }

    /// a → b (exit)。
    fn line() -> (Topology, NodeId, NodeId) {
        let mut t = Topology::new();
        let a = t.add_node();
        let b = t.add_node();
        t.route_done(a, b);
        t.set_exit(b);
        t.set_entry(a);
        (t, a, b)
    }

    // --- 入場 ---

    #[test]
    fn enter_starts_at_round_one_with_node_ceiling() {
        let (mut t, a, b) = line();
        t.set_max_rounds(b, nz(3));
        assert_eq!(t.entry_cursor(), at(a, 1, None));
        assert_eq!(t.enter(b), at(b, 1, Some(3)));
    }

    // --- Done ---

    #[test]
    fn done_routes_downstream_entering_target() {
        let (mut t, a, b) = line();
        t.set_max_rounds(b, nz(2));
        assert_eq!(
            t.step(at(a, 5, None), done(7)),
            Ok(Transition::Next {
                cursor: at(b, 1, Some(2)),
                input: 7
            })
        );
    }

    #[test]
    fn done_at_exit_halts() {
        let (t, _, b) = line();
        assert_eq!(
            t.step(t.enter(b), done(7)),
            Ok(Transition::Halted(Voyage::RoundTrip(Outcome::Done(7))))
        );
    }

    #[test]
    fn done_without_route_is_dangling() {
        let mut t = Topology::new();
        let a = t.add_node();
        assert_eq!(
            t.step(t.enter(a), done(1)),
            Err(GraphError::DanglingDone(a))
        );
    }

    // --- Failed ---

    #[test]
    fn failed_routes_to_failed_target() {
        let (mut t, a, b) = line();
        let cleanup = t.add_node();
        t.route_failed(a, cleanup);
        let _ = b;
        assert_eq!(
            t.step(t.enter(a), failed(4)),
            Ok(Transition::Next {
                cursor: t.enter(cleanup),
                input: 4
            })
        );
    }

    #[test]
    fn failed_without_route_halts_even_off_exit() {
        let (t, a, _) = line();
        assert_eq!(
            t.step(t.enter(a), failed(4)),
            Ok(Transition::Halted(Voyage::RoundTrip(Outcome::Failed(4))))
        );
    }

    #[test]
    fn failed_route_wins_at_exit_node() {
        // done は Exit、 failed は recovery ── 非対称 routing (ADR-0014 D3)。
        let (mut t, a, b) = line();
        t.route_failed(b, a);
        assert_eq!(
            t.step(t.enter(b), failed(4)),
            Ok(Transition::Next {
                cursor: t.enter(a),
                input: 4
            })
        );
    }

    // --- OneWay ---

    #[test]
    fn oneway_at_exit_halts_regardless_of_spread() {
        let (mut t, a, b) = line();
        t.set_spread(b, Spread::Ok);
        t.add_neighbor(b, a);
        assert_eq!(
            t.step(t.enter(b), Voyage::OneWay(3)),
            Ok(Transition::Halted(Voyage::OneWay(3)))
        );
    }

    #[test]
    fn oneway_spread_ng_sinks() {
        let (t, a, _) = line();
        assert_eq!(
            t.step(t.enter(a), Voyage::<i32, i32, i32>::OneWay(3)),
            Ok(Transition::Sink)
        );
    }

    #[test]
    fn oneway_spread_ok_fans_out_to_entered_neighbors() {
        let (mut t, a, b) = line();
        let c = t.add_node();
        t.set_max_rounds(c, nz(5));
        t.set_spread(a, Spread::Ok);
        t.add_neighbor(a, b);
        t.add_neighbor(a, c);
        assert_eq!(
            t.step(t.enter(a), Voyage::<i32, i32, i32>::OneWay(3)),
            Ok(Transition::FanOut {
                targets: vec![at(b, 1, None), at(c, 1, Some(5))],
                payload: 3
            })
        );
    }

    // --- Reborn / ceiling ---

    #[test]
    fn reborn_without_ceiling_loops_forever() {
        let (t, a, _) = line();
        assert_eq!(
            t.step(at(a, u32::MAX - 1, None), reborn(1)),
            Ok(Transition::Next {
                cursor: at(a, u32::MAX, None),
                input: 1
            })
        );
    }

    #[test]
    fn reborn_below_ceiling_advances_round() {
        let (t, a, _) = line();
        assert_eq!(
            t.step(at(a, 2, Some(3)), reborn(9)),
            Ok(Transition::Next {
                cursor: at(a, 3, Some(3)),
                input: 9
            })
        );
    }

    #[test]
    fn reborn_at_ceiling_halts_with_checkpoint() {
        let (t, a, _) = line();
        assert_eq!(
            t.step(at(a, 3, Some(3)), reborn(9)),
            Ok(Transition::Halted(Voyage::RoundTrip(Outcome::Reborn(
                Checkpoint {
                    cursor: at(a, 3, Some(3)),
                    value: 9
                }
            ))))
        );
    }

    #[test]
    fn resume_continues_next_round_with_extended_ceiling() {
        let cp = Checkpoint {
            cursor: at(0, 3, Some(3)),
            value: 9,
        };
        assert_eq!(cp.resume(nz(3)), (at(0, 4, Some(6)), 9));
    }

    #[test]
    fn resumed_cursor_does_not_halt_immediately() {
        // round 4 を静的 max_rounds = 3 と比べて即停止する罠を踏まない (ADR-0014 D4)。
        let (mut t, a, _) = line();
        t.set_max_rounds(a, nz(3));
        let cp = Checkpoint {
            cursor: at(a, 3, Some(3)),
            value: 0,
        };
        let (cursor, v) = cp.resume(nz(3));
        assert_eq!(
            t.step(cursor, reborn(v)),
            Ok(Transition::Next {
                cursor: at(a, 5, Some(6)),
                input: 0
            })
        );
    }

    #[test]
    fn resume_saturates_instead_of_overflowing() {
        let cp = Checkpoint {
            cursor: at(0, u32::MAX, Some(u32::MAX)),
            value: (),
        };
        assert_eq!(cp.resume(nz(1)), (at(0, u32::MAX, Some(u32::MAX)), ()));
    }
}
