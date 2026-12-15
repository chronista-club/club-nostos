//! [`Graph`] ── node 集合 + [`Topology`]。 `impl Node for Graph` で自己入れ子する。

use alloc::boxed::Box;
use alloc::vec::Vec;
use core::num::NonZeroU32;
use nostos::{Outcome, Voyage};

use crate::node::Node;
use crate::topology::{Checkpoint, Cursor, GraphError, NodeId, Spread, Topology, Transition};

/// `nostos` primitive を node とする有向グラフ。
///
/// node = [`Node`]、 edge = [`Voyage`] routing。 routing は [`Topology`] が持ち、
/// `Graph` は [`Topology::step`] を work-list で回す runner (ADR-0014)。
/// `Done` は下流 node か出口へ、 `Reborn` は self-loop (時間の再帰、 ceiling で一時停止)、
/// `Failed` は failed route または graph 終端へ、 `OneWay` は [`Spread`] policy に従い
/// fan-out (空間の再帰) または sink。
///
/// [`Graph`] 自身が [`Node`] を実装するため、 `Graph` を別の `Graph` の node として
/// 畳める ── graph が graph に入れ子する (深さの再帰、 ADR-0005 D6)。
///
/// # Examples
///
/// ```
/// use nostos::{Outcome, Voyage};
/// use nostos_graph::{Graph, Node};
///
/// struct Identity;
/// impl Node<i32> for Identity {
///     fn drive(&self, input: i32) -> Voyage<i32, i32, i32> {
///         Voyage::RoundTrip(Outcome::Done(input))
///     }
/// }
///
/// let mut graph: Graph<i32> = Graph::new();
/// let n = graph.add_node(Box::new(Identity));
/// graph.set_entry(n);
/// graph.set_exit(n);
/// assert_eq!(graph.evaluate(7), Ok(Voyage::RoundTrip(Outcome::Done(7))));
/// ```
pub struct Graph<V> {
    nodes: Vec<Box<dyn Node<V>>>,
    topology: Topology,
}

impl<V> Graph<V> {
    /// 空の graph を作る。 node を [`add_node`](Graph::add_node) で足し、
    /// [`set_entry`](Graph::set_entry) / [`set_exit`](Graph::set_exit) で境界を設定する。
    pub fn new() -> Self {
        Graph {
            nodes: Vec::new(),
            topology: Topology::new(),
        }
    }

    /// routing を持つ [`Topology`]。
    pub fn topology(&self) -> &Topology {
        &self.topology
    }

    /// node を追加し、 その [`NodeId`] を返す。
    pub fn add_node(&mut self, node: Box<dyn Node<V>>) -> NodeId {
        self.nodes.push(node);
        self.topology.add_node()
    }

    /// [`Topology::route_done`]。
    pub fn route_done(&mut self, from: NodeId, to: NodeId) {
        self.topology.route_done(from, to);
    }

    /// [`Topology::route_failed`]。
    pub fn route_failed(&mut self, from: NodeId, to: NodeId) {
        self.topology.route_failed(from, to);
    }

    /// [`Topology::set_spread`]。
    pub fn set_spread(&mut self, node: NodeId, spread: Spread) {
        self.topology.set_spread(node, spread);
    }

    /// [`Topology::add_neighbor`]。
    pub fn add_neighbor(&mut self, from: NodeId, to: NodeId) {
        self.topology.add_neighbor(from, to);
    }

    /// [`Topology::set_max_rounds`]。
    pub fn set_max_rounds(&mut self, node: NodeId, max_rounds: NonZeroU32) {
        self.topology.set_max_rounds(node, max_rounds);
    }

    /// [`Topology::set_entry`]。
    pub fn set_entry(&mut self, id: NodeId) {
        self.topology.set_entry(id);
    }

    /// [`Topology::set_exit`] ── 複数の exit node を持てる。
    pub fn set_exit(&mut self, id: NodeId) {
        self.topology.set_exit(id);
    }

    /// graph を `input` から評価し、 終端または一時停止の [`Voyage`] を返す。
    ///
    /// 最初の [`Transition::Halted`] で止まる。 ceiling 到達は
    /// `RoundTrip(Reborn(Checkpoint))` で返り、 [`resume`](Graph::resume) で続きを駆動できる。
    /// 構造的不整合は [`GraphError`]。
    ///
    /// `OneWay` の `Spread::Ok` fan-out は payload を複数 node へ複製するため、
    /// `V: Clone` を要する。
    pub fn evaluate(&self, input: V) -> Result<Voyage<V, Checkpoint<V>, V>, GraphError>
    where
        V: Clone,
    {
        self.run(self.topology.entry_cursor(), input)
    }

    /// 一時停止した `checkpoint` から、 ceiling を `extra_rounds` 延長して再開する。
    pub fn resume(
        &self,
        checkpoint: Checkpoint<V>,
        extra_rounds: NonZeroU32,
    ) -> Result<Voyage<V, Checkpoint<V>, V>, GraphError>
    where
        V: Clone,
    {
        let (cursor, input) = checkpoint.resume(extra_rounds);
        self.run(cursor, input)
    }

    /// push 型 work-list ── node を `drive` し、 [`Topology::step`] の遷移に従う。
    fn run(&self, cursor: Cursor, input: V) -> Result<Voyage<V, Checkpoint<V>, V>, GraphError>
    where
        V: Clone,
    {
        let mut worklist: Vec<(Cursor, V)> = Vec::new();
        worklist.push((cursor, input));

        while let Some((cursor, value)) = worklist.pop() {
            let voyage = self.nodes[cursor.node].drive(value);
            match self.topology.step(cursor, voyage)? {
                Transition::Next { cursor, input } => worklist.push((cursor, input)),
                Transition::FanOut { targets, payload } => {
                    for target in targets {
                        worklist.push((target, payload.clone()));
                    }
                }
                Transition::Sink => {}
                Transition::Halted(voyage) => return Ok(voyage),
            }
        }
        Err(GraphError::ExitUnreached)
    }
}

impl<V> Default for Graph<V> {
    fn default() -> Self {
        Self::new()
    }
}

/// `Graph` 自身が [`Node`] ── graph を別の graph の node として畳める (ADR-0005 D6)。
///
/// 一時停止 `Reborn(Checkpoint)` は `Reborn(checkpoint.value)` に畳まれる ──
/// 外側 graph は self-loop として内側 graph を entry から再駆動する (ADR-0014 D5)。
/// 構造的不整合 ([`GraphError`]) は graph 構築のバグであり、 ここでは panic する。
/// 事前に検証したい場合は [`Graph::evaluate`] を直接使う。
impl<V: Clone> Node<V> for Graph<V> {
    fn drive(&self, input: V) -> Voyage<V, V, V> {
        match self.evaluate(input).expect("malformed graph") {
            Voyage::RoundTrip(Outcome::Done(v)) => Voyage::RoundTrip(Outcome::Done(v)),
            Voyage::RoundTrip(Outcome::Reborn(cp)) => Voyage::RoundTrip(Outcome::Reborn(cp.value)),
            Voyage::RoundTrip(Outcome::Failed(v)) => Voyage::RoundTrip(Outcome::Failed(v)),
            Voyage::OneWay(v) => Voyage::OneWay(v),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::rc::Rc;
    use core::cell::Cell;

    // --- テスト用 Node ---

    /// 受けた値をそのまま `Done`。
    struct Identity;
    impl Node<i32> for Identity {
        fn drive(&self, input: i32) -> Voyage<i32, i32, i32> {
            Voyage::RoundTrip(Outcome::Done(input))
        }
    }

    /// `limit` 未満は `Reborn(input+1)`、 到達で `Done`。
    struct CountTo {
        limit: i32,
    }
    impl Node<i32> for CountTo {
        fn drive(&self, input: i32) -> Voyage<i32, i32, i32> {
            if input < self.limit {
                Voyage::RoundTrip(Outcome::Reborn(input + 1))
            } else {
                Voyage::RoundTrip(Outcome::Done(input))
            }
        }
    }

    /// 常に `Failed`。
    struct Fail;
    impl Node<i32> for Fail {
        fn drive(&self, input: i32) -> Voyage<i32, i32, i32> {
            Voyage::RoundTrip(Outcome::Failed(input))
        }
    }

    /// 常に `OneWay(input)` ── 一方向に payload を発する。
    struct Notify;
    impl Node<i32> for Notify {
        fn drive(&self, input: i32) -> Voyage<i32, i32, i32> {
            Voyage::OneWay(input)
        }
    }

    /// 駆動されるたび counter を増やし、 `OneWay(input)` (sink) を返す。
    struct Hit(Rc<Cell<i32>>);
    impl Node<i32> for Hit {
        fn drive(&self, input: i32) -> Voyage<i32, i32, i32> {
            self.0.set(self.0.get() + 1);
            Voyage::OneWay(input)
        }
    }

    #[test]
    fn linear_chain_routes_done_downstream() {
        let mut g: Graph<i32> = Graph::new();
        let a = g.add_node(Box::new(Identity));
        let b = g.add_node(Box::new(Identity));
        g.route_done(a, b);
        g.set_entry(a);
        g.set_exit(b);
        assert_eq!(g.evaluate(5), Ok(Voyage::RoundTrip(Outcome::Done(5))));
    }

    #[test]
    fn reborn_drives_self_loop() {
        let mut g: Graph<i32> = Graph::new();
        let n = g.add_node(Box::new(CountTo { limit: 3 }));
        g.set_entry(n);
        g.set_exit(n);
        // 0 → 1 → 2 → 3 と Reborn self-loop、 3 で Done。
        assert_eq!(g.evaluate(0), Ok(Voyage::RoundTrip(Outcome::Done(3))));
    }

    #[test]
    fn failed_at_exit_is_graph_output() {
        let mut g: Graph<i32> = Graph::new();
        let n = g.add_node(Box::new(Fail));
        g.set_entry(n);
        g.set_exit(n);
        assert_eq!(g.evaluate(7), Ok(Voyage::RoundTrip(Outcome::Failed(7))));
    }

    #[test]
    fn failed_routes_to_failed_target() {
        let mut g: Graph<i32> = Graph::new();
        let a = g.add_node(Box::new(Fail));
        let b = g.add_node(Box::new(Identity));
        g.route_failed(a, b);
        g.set_entry(a);
        g.set_exit(b);
        // a が Failed(7) → failed route で b へ → b が Done(7)。
        assert_eq!(g.evaluate(7), Ok(Voyage::RoundTrip(Outcome::Done(7))));
    }

    #[test]
    fn oneway_at_exit_is_graph_output() {
        let mut g: Graph<i32> = Graph::new();
        let n = g.add_node(Box::new(Notify));
        g.set_entry(n);
        g.set_exit(n);
        assert_eq!(g.evaluate(1), Ok(Voyage::OneWay(1)));
    }

    #[test]
    fn oneway_sink_at_non_exit_leaves_exit_unreached() {
        let mut g: Graph<i32> = Graph::new();
        let a = g.add_node(Box::new(Notify));
        let b = g.add_node(Box::new(Identity));
        g.set_entry(a);
        g.set_exit(b);
        // a の OneWay は spread 既定 Ng = sink、 exit b に到達しない。
        assert_eq!(g.evaluate(1), Err(GraphError::ExitUnreached));
    }

    #[test]
    fn oneway_spread_ok_fans_out_to_neighbor() {
        let mut g: Graph<i32> = Graph::new();
        let a = g.add_node(Box::new(Notify));
        let b = g.add_node(Box::new(Identity));
        g.set_spread(a, Spread::Ok);
        g.add_neighbor(a, b);
        g.set_entry(a);
        g.set_exit(b);
        // a が OneWay(7) → spread Ok → payload 7 を b へ fan-out → b が Done(7)。
        assert_eq!(g.evaluate(7), Ok(Voyage::RoundTrip(Outcome::Done(7))));
    }

    #[test]
    fn oneway_spread_ok_drives_every_neighbor() {
        let hits = Rc::new(Cell::new(0));
        let mut g: Graph<i32> = Graph::new();
        let a = g.add_node(Box::new(Notify));
        let b = g.add_node(Box::new(Hit(hits.clone())));
        let c = g.add_node(Box::new(Hit(hits.clone())));
        let d = g.add_node(Box::new(Identity));
        g.set_spread(a, Spread::Ok);
        g.add_neighbor(a, b);
        g.add_neighbor(a, c);
        g.set_entry(a);
        g.set_exit(d); // d は到達不能 ── fan-out は exit short-circuit せず全て走る
        // a OneWay → b, c へ fan-out。 b, c は Hit (sink)、 d 未到達。
        assert_eq!(g.evaluate(7), Err(GraphError::ExitUnreached));
        // 評価順序に依らず b・c の両方が駆動された。
        assert_eq!(hits.get(), 2);
    }

    #[test]
    fn dangling_done_is_error() {
        let mut g: Graph<i32> = Graph::new();
        let a = g.add_node(Box::new(Identity));
        let b = g.add_node(Box::new(Identity));
        g.set_entry(a);
        g.set_exit(b);
        // a は Done を出すが done route が無い、 かつ a != exit。
        assert_eq!(g.evaluate(5), Err(GraphError::DanglingDone(a)));
    }

    #[test]
    fn reborn_pauses_at_ceiling_with_checkpoint() {
        let mut g: Graph<i32> = Graph::new();
        let n = g.add_node(Box::new(CountTo { limit: 10 }));
        g.set_max_rounds(n, NonZeroU32::new(3).unwrap());
        g.set_entry(n);
        g.set_exit(n);
        // round 1: 0→1, round 2: 1→2, round 3: 2→3 で ceiling ── Reborn(3) で一時停止。
        let paused = g.evaluate(0);
        let expected = Checkpoint {
            cursor: Cursor {
                node: n,
                round: 3,
                ceiling: Some(3),
            },
            value: 3,
        };
        assert_eq!(paused, Ok(Voyage::RoundTrip(Outcome::Reborn(expected))));
    }

    #[test]
    fn resume_continues_from_checkpoint() {
        let mut g: Graph<i32> = Graph::new();
        let n = g.add_node(Box::new(CountTo { limit: 10 }));
        g.set_max_rounds(n, NonZeroU32::new(3).unwrap());
        g.set_entry(n);
        g.set_exit(n);
        let Ok(Voyage::RoundTrip(Outcome::Reborn(cp))) = g.evaluate(0) else {
            panic!("expected pause");
        };
        // 3 周延長 ── round 4..6 で 3→6、 再び一時停止。
        let Ok(Voyage::RoundTrip(Outcome::Reborn(cp))) = g.resume(cp, NonZeroU32::new(3).unwrap())
        else {
            panic!("expected second pause");
        };
        assert_eq!(
            (cp.cursor.round, cp.cursor.ceiling, cp.value),
            (6, Some(6), 6)
        );
        // 十分延長すれば Done(10) まで駆動しきる。
        assert_eq!(
            g.resume(cp, NonZeroU32::new(10).unwrap()),
            Ok(Voyage::RoundTrip(Outcome::Done(10)))
        );
    }

    #[test]
    fn multiple_exits_without_merge_node() {
        // a が Failed → cleanup (exit) で終端。 本線 b も exit。
        let mut g: Graph<i32> = Graph::new();
        let a = g.add_node(Box::new(Fail));
        let b = g.add_node(Box::new(Identity));
        let cleanup = g.add_node(Box::new(Identity));
        g.route_done(a, b);
        g.route_failed(a, cleanup);
        g.set_exit(b);
        g.set_exit(cleanup);
        g.set_entry(a);
        assert_eq!(g.evaluate(2), Ok(Voyage::RoundTrip(Outcome::Done(2))));
    }

    #[test]
    fn nested_pause_folds_to_reborn_value() {
        let mut inner: Graph<i32> = Graph::new();
        let i = inner.add_node(Box::new(CountTo { limit: 10 }));
        inner.set_max_rounds(i, NonZeroU32::new(2).unwrap());
        inner.set_entry(i);
        inner.set_exit(i);
        assert_eq!(inner.drive(0), Voyage::RoundTrip(Outcome::Reborn(2)));
    }

    #[test]
    fn graph_nests_in_graph() {
        // inner graph ── Identity 1 個。
        let mut inner: Graph<i32> = Graph::new();
        let i = inner.add_node(Box::new(Identity));
        inner.set_entry(i);
        inner.set_exit(i);

        // outer graph ── inner graph を 1 個の node として畳む (ADR-0005 D6)。
        let mut outer: Graph<i32> = Graph::new();
        let nested = outer.add_node(Box::new(inner));
        outer.set_entry(nested);
        outer.set_exit(nested);

        assert_eq!(outer.evaluate(9), Ok(Voyage::RoundTrip(Outcome::Done(9))));
    }
}
