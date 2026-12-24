import NostosGraph

/-
  NostosGraph.lean は実際の Rust (crates/nostos-graph/src/topology.rs) から生成された定義。
  このファイルには ADR-0014 の遷移表 (D3) と周回上限 (D4) を仕様として書き、
  生成された `Topology::route` / `Cursor::resumed` が一致することを証明する。

  `route` は値を剥がした遷移の判断。 公開 API の `Topology::step` は、 これに値を載せ直す
  だけの薄い包みで、 Rust テストで確かめる (Lean の対象外)。
-/
namespace NostosGraphProof

open Aeneas Aeneas.Std Result
open NostosGraphGenerated NostosGraphGenerated.topology

/-! ### 準備 -/

/-- `t.routes` の `n` 番目が `r` である (= `n` は範囲内)。 -/
abbrev RouteAt (t : Topology) (n : Usize) (r : Routing) : Prop :=
  t.routes[n.val]? = some r

/-- 仕様: node `n` への入場 cursor ── round 1、 ceiling は node の `max_rounds`。 -/
def entered (t : Topology) (n : Usize) : Cursor :=
  { node := n, round := 1#u32,
    ceiling := match t.routes[n.val]? with
      | some r => r.max_rounds
      | none => none }

theorem index_ok (t : Topology) (n : Usize) (r : Routing) (hr : RouteAt t n r) :
    alloc.vec.Vec.index (core.slice.index.SliceIndexUsizeSlice Routing) t.routes n = ok r := by
  rw [alloc.vec.Vec.index_slice_index]
  unfold alloc.vec.Vec.index_usize
  rw [hr]

theorem enter_ok (t : Topology) (n : Usize) (h : n.val < t.routes.length) :
    Topology.enter t n = ok (entered t n) := by
  unfold Topology.enter entered
  rw [alloc.vec.Vec.index_slice_index]
  unfold alloc.vec.Vec.index_usize
  have : t.routes[n.val]? = some t.routes.val[n.val] := by
    simp_all [alloc.vec.Vec.getElem?_Nat_eq]
  simp [this]

theorem sat_add_val (x y : U32) :
    (core.num.U32.saturating_add x y).val = min U32.max (x.val + y.val) := by
  simp only [core.num.U32.saturating_add, UScalar.saturating_add, UScalar.val]
  simp
  left; scalar_tac

/-- fan-out 先は、 近傍それぞれへの入場 cursor を順に並べたもの。 -/
theorem fan_out_spec (t : Topology) (s : Slice Usize)
    (hall : ∀ n ∈ s.val, n.val < t.routes.length) :
    Topology.fan_out t s ⦃ v => v.val = s.val.map (entered t) ⦄ := by
  unfold Topology.fan_out Topology.fan_out_loop
  apply loop.spec_decr_nat
    (fun (p : alloc.vec.Vec Cursor × Usize) => s.length - p.2.val)
    (fun p => p.2.val ≤ s.length ∧ p.1.val = (s.val.take p.2.val).map (entered t))
  · rintro ⟨targets, i⟩ ⟨hi, hinv⟩
    unfold Topology.fan_out_loop.body
    simp only
    split
    · rename_i hlt
      simp only at hi hinv
      have hlt' : i.val < s.length := by scalar_tac
      step*
      have hmem : i2.val < t.routes.length := by
        rw [i2_post]; exact hall _ (List.getElem_mem _)
      rw [enter_ok t i2 hmem, bind_ok]
      have hlen : targets.val.length < Usize.max := by
        rw [hinv]; simp; scalar_tac
      step*
      refine ⟨by scalar_tac, ?_, by scalar_tac⟩
      rw [targets1_post, hinv, i3_post, List.take_add_one, List.getElem?_eq_getElem hlt',
        i2_post, List.map_append]
      rfl
    · simp only at hi hinv
      simp only [WP.spec_ok]
      have : i.val = s.length := by scalar_tac
      simp_all
  · simp [alloc.vec.Vec.with_capacity]

/-! ### Done (D3) -/

theorem done_routes_next (t : Topology) (c : Cursor) (r : Routing) (target : Usize)
    (hr : RouteAt t c.node r) (hd : r.done = some (.Next target))
    (ht : target.val < t.routes.length) :
    Topology.route t c .Done = ok (.Ok (.Next (entered t target))) := by
  unfold Topology.route
  rw [index_ok t c.node r hr, bind_ok]
  simp only [hd, enter_ok t target ht, bind_ok]

theorem done_at_exit_halts (t : Topology) (c : Cursor) (r : Routing)
    (hr : RouteAt t c.node r) (hd : r.done = some .Exit) :
    Topology.route t c .Done = ok (.Ok .Halt) := by
  unfold Topology.route
  rw [index_ok t c.node r hr, bind_ok]
  simp only [hd]

theorem done_without_route_dangles (t : Topology) (c : Cursor) (r : Routing)
    (hr : RouteAt t c.node r) (hd : r.done = none) :
    Topology.route t c .Done = ok (.Err (.DanglingDone c.node)) := by
  unfold Topology.route
  rw [index_ok t c.node r hr, bind_ok]
  simp only [hd]

/-! ### Failed (D3): exit node でも failed route があればそちらへ -/

theorem failed_routes_next (t : Topology) (c : Cursor) (r : Routing) (target : Usize)
    (hr : RouteAt t c.node r) (hf : r.failed = some target)
    (ht : target.val < t.routes.length) :
    Topology.route t c .Failed = ok (.Ok (.Next (entered t target))) := by
  unfold Topology.route
  rw [index_ok t c.node r hr, bind_ok]
  simp only [hf, enter_ok t target ht, bind_ok]

theorem failed_without_route_halts (t : Topology) (c : Cursor) (r : Routing)
    (hr : RouteAt t c.node r) (hf : r.failed = none) :
    Topology.route t c .Failed = ok (.Ok .Halt) := by
  unfold Topology.route
  rw [index_ok t c.node r hr, bind_ok]
  simp only [hf]

/-! ### OneWay (D3): exit は spread より優先 -/

theorem oneway_at_exit_halts (t : Topology) (c : Cursor) (r : Routing)
    (hr : RouteAt t c.node r) (hd : r.done = some .Exit) :
    Topology.route t c .OneWay = ok (.Ok .Halt) := by
  unfold Topology.route
  rw [index_ok t c.node r hr, bind_ok]
  simp only [hd]

theorem oneway_ng_sinks (t : Topology) (c : Cursor) (r : Routing)
    (hr : RouteAt t c.node r) (hd : r.done ≠ some .Exit) (hs : r.spread = .Ng) :
    Topology.route t c .OneWay = ok (.Ok .Sink) := by
  unfold Topology.route
  rw [index_ok t c.node r hr, bind_ok]
  match h : r.done with
  | none => simp only [hs]
  | some (.Next _) => simp only [hs]
  | some .Exit => exact absurd h hd

theorem oneway_ok_fans_out (t : Topology) (c : Cursor) (r : Routing)
    (hr : RouteAt t c.node r) (hd : r.done ≠ some .Exit) (hs : r.spread = .Ok)
    (hall : ∀ n ∈ r.neighbors.val, n.val < t.routes.length) :
    Topology.route t c .OneWay ⦃ m =>
      ∃ v, m = .Ok (.FanOut v) ∧ v.val = r.neighbors.val.map (entered t) ⦄ := by
  unfold Topology.route
  rw [index_ok t c.node r hr, bind_ok]
  have hderef : (alloc.vec.Vec.deref r.neighbors).val = r.neighbors.val := by
    simp only [alloc.vec.Vec.deref, Slice.from_val]
  have hf := fan_out_spec t (alloc.vec.Vec.deref r.neighbors) (by rw [hderef]; exact hall)
  match h : r.done with
  | none =>
    simp only [hs]
    apply WP.spec_bind hf
    intro v hv
    rw [WP.spec_ok]
    exact ⟨v, rfl, by rw [hv, hderef]⟩
  | some (.Next _) =>
    simp only [hs]
    apply WP.spec_bind hf
    intro v hv
    rw [WP.spec_ok]
    exact ⟨v, rfl, by rw [hv, hderef]⟩
  | some .Exit => exact absurd h hd

/-! ### Reborn (D4): ceiling 到達で一時停止、 未満なら round + 1 -/

theorem reborn_at_ceiling_halts (t : Topology) (c : Cursor) (r : Routing) (k : U32)
    (hr : RouteAt t c.node r) (hk : c.ceiling = some k) (hge : k.val ≤ c.round.val) :
    Topology.route t c .Reborn = ok (.Ok .Halt) := by
  unfold Topology.route
  rw [index_ok t c.node r hr, bind_ok]
  simp only [hk]
  split
  · rfl
  · scalar_tac

theorem reborn_below_ceiling_advances (t : Topology) (c : Cursor) (r : Routing) (k : U32)
    (hr : RouteAt t c.node r) (hk : c.ceiling = some k) (hlt : c.round.val < k.val) :
    ∃ c', Topology.route t c .Reborn = ok (.Ok (.Next c'))
      ∧ c'.node = c.node ∧ c'.ceiling = c.ceiling ∧ c'.round.val = c.round.val + 1 := by
  unfold Topology.route
  rw [index_ok t c.node r hr, bind_ok]
  simp only [hk]
  split
  · scalar_tac
  · simp only [lift, bind_ok]
    refine ⟨_, rfl, rfl, rfl, ?_⟩
    rw [sat_add_val]
    scalar_tac

theorem reborn_unbounded_advances (t : Topology) (c : Cursor) (r : Routing)
    (hr : RouteAt t c.node r) (hk : c.ceiling = none) :
    ∃ c', Topology.route t c .Reborn = ok (.Ok (.Next c'))
      ∧ c'.node = c.node ∧ c'.ceiling = none
      ∧ c'.round.val = min U32.max (c.round.val + 1) := by
  unfold Topology.route
  rw [index_ok t c.node r hr, bind_ok]
  simp only [hk, lift, bind_ok]
  exact ⟨_, rfl, rfl, rfl, by rw [sat_add_val]; rfl⟩

/-! ### Resume (D4): round + 1 から ceiling を延長 -/

theorem resumed_extends_ceiling (c : Cursor) (k extra : U32)
    (hk : c.ceiling = some k) (hround : c.round.val < U32.max)
    (hceil : k.val + extra.val ≤ U32.max) :
    ∃ c', Cursor.resumed c extra = ok c'
      ∧ c'.node = c.node ∧ c'.round.val = c.round.val + 1
      ∧ ∃ k', c'.ceiling = some k' ∧ k'.val = k.val + extra.val := by
  unfold Cursor.resumed
  simp only [hk, lift, bind_ok]
  refine ⟨_, rfl, rfl, ?_, _, rfl, ?_⟩
  · rw [sat_add_val]; scalar_tac
  · rw [sat_add_val]; scalar_tac

/-- 一時停止した cursor (round = ceiling) を `extra ≥ 1` で再開すると、 round は ceiling
    以下に戻り、 そこから ceiling までちょうど `extra` 周駆動できる
    (再開直後に静的な上限と比べて止まる罠が無い)。 -/
theorem resume_grants_exactly_extra_rounds (c : Cursor) (k extra : U32)
    (hk : c.ceiling = some k) (hpaused : c.round.val = k.val) (hextra : 1 ≤ extra.val)
    (hceil : k.val + extra.val ≤ U32.max) :
    ∃ c' k', Cursor.resumed c extra = ok c' ∧ c'.ceiling = some k'
      ∧ c'.round.val ≤ k'.val ∧ k'.val + 1 - c'.round.val = extra.val := by
  obtain ⟨c', h, -, hr, k', hk', hv⟩ :=
    resumed_extends_ceiling c k extra hk (by scalar_tac) hceil
  exact ⟨c', k', h, hk', by scalar_tac, by scalar_tac⟩

#print axioms fan_out_spec
#print axioms done_routes_next
#print axioms done_at_exit_halts
#print axioms done_without_route_dangles
#print axioms failed_routes_next
#print axioms failed_without_route_halts
#print axioms oneway_at_exit_halts
#print axioms oneway_ng_sinks
#print axioms oneway_ok_fans_out
#print axioms reborn_at_ceiling_halts
#print axioms reborn_below_ceiling_advances
#print axioms reborn_unbounded_advances
#print axioms resumed_extends_ceiling
#print axioms resume_grants_exactly_extra_rounds

end NostosGraphProof
