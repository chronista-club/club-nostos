#!/usr/bin/env bun
/** 実ソースを再生成して証明する。--mutation-test は一時コピーだけを壊す。 */

import {
  copyFileSync,
  cpSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  statSync,
  symlinkSync,
  writeFileSync,
} from "node:fs";
import { homedir, tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { parseArgs } from "node:util";

const PROOF = import.meta.dir;
const REPO = resolve(PROOF, "../..");
const AENEAS_REV = "2e3d4488280bb8a95411db81019a7854a784861f";
const AENEAS_VERSION = "aeneas nightly-2026.11.21-2e3d448";
const CHARON_VERSION = "0.1.322 (9e193f0317dacc822cc864c1798b117c70dcf7df)";
const RUST_TOOLCHAIN = "nightly-2026-09-17";
const DATA = process.env.XDG_DATA_HOME ?? join(homedir(), ".local/share");
const TOOLS = resolve(process.env.AENEAS_HOME ?? join(DATA, "nostos-formal/aeneas-2e3d448"));

/** 一時コピーの Rust に入れる誤り。breaks の定理だけが証明に失敗する必要がある。 */
type Mutation = { name: string; from: string; to: string; breaks: string[]; expect: string[] };

/** 実 Rust から抽出して証明する単位。 */
type Target = {
  name: string;
  /** Cargo crate (リポジトリルートからの manifest)。 */
  manifest: string;
  /** Charon の --start-from。 */
  startFrom: string[];
  /** LLBC の名前。Aeneas はこれから生成ファイル名を決める (nostos_graph → NostosGraph.lean)。 */
  llbc: string;
  namespace: string;
  /** 生成される Lean モジュール名 (= ファイル名)。 */
  module: string;
  proof: string;
  proofNamespace: string;
  theorems: string[];
  /** 定理が依存してよい公理。 */
  allowedAxioms: string[];
  /** mutation を入れる Rust ソース (リポジトリルートから)。 */
  source: string;
  mutations: Mutation[];
};

const OUTCOME_METHODS = ["is_done", "is_reborn", "is_failed", "done", "reborn", "failed"] as const;
const OUTCOME_MUTATIONS: Record<typeof OUTCOME_METHODS[number], { from: string; to: string; cases: string[] }> = {
  is_done: {
    from: "matches!(self, Outcome::Done(_))",
    to: "matches!(self, Outcome::Reborn(_))",
    cases: ["Done", "Reborn"],
  },
  is_reborn: {
    from: "matches!(self, Outcome::Reborn(_))",
    to: "matches!(self, Outcome::Failed(_))",
    cases: ["Reborn", "Failed"],
  },
  is_failed: {
    from: "matches!(self, Outcome::Failed(_))",
    to: "matches!(self, Outcome::Done(_))",
    cases: ["Done", "Failed"],
  },
  done: {
    from: "Outcome::Done(o) => Some(o),",
    to: "Outcome::Done(_o) => None,",
    cases: ["Done"],
  },
  reborn: {
    from: "Outcome::Reborn(i) => Some(i),",
    to: "Outcome::Reborn(_i) => None,",
    cases: ["Reborn"],
  },
  failed: {
    from: "Outcome::Failed(e) => Some(e),",
    to: "Outcome::Failed(_e) => None,",
    cases: ["Failed"],
  },
};

const GRAPH_ENTERED = ["done_routes_next", "failed_routes_next", "fan_out_spec", "oneway_ok_fans_out"];

const TARGETS: Target[] = [
  {
    name: "outcome",
    manifest: "crates/nostos-core/Cargo.toml",
    startFrom: OUTCOME_METHODS.map((method) => `crate::outcome::Outcome::${method}`),
    llbc: "nostos",
    namespace: "NostosGenerated",
    module: "Nostos",
    proof: "NostosProof.lean",
    proofNamespace: "NostosProof",
    theorems: OUTCOME_METHODS.map((method) => `${method}_matches_spec`),
    allowedAxioms: ["propext", "Quot.sound"],
    source: "crates/nostos-core/src/outcome.rs",
    mutations: OUTCOME_METHODS.map((method) => ({
      name: method,
      from: OUTCOME_MUTATIONS[method].from,
      to: OUTCOME_MUTATIONS[method].to,
      breaks: [`${method}_matches_spec`],
      expect: ["Tactic `rfl` failed", ...OUTCOME_MUTATIONS[method].cases.map((variant) => `case ${variant}`)],
    })),
  },
  {
    name: "graph",
    manifest: "crates/nostos-graph/Cargo.toml",
    startFrom: ["crate::topology::Topology::route", "crate::topology::Cursor::resumed"],
    llbc: "nostos_graph",
    namespace: "NostosGraphGenerated",
    module: "NostosGraph",
    proof: "NostosGraphProof.lean",
    proofNamespace: "NostosGraphProof",
    theorems: [
      "fan_out_spec",
      "done_routes_next", "done_at_exit_halts", "done_without_route_dangles",
      "failed_routes_next", "failed_without_route_halts",
      "oneway_at_exit_halts", "oneway_ng_sinks", "oneway_ok_fans_out",
      "reborn_at_ceiling_halts", "reborn_below_ceiling_advances", "reborn_unbounded_advances",
      "resumed_extends_ceiling", "resume_grants_exactly_extra_rounds",
    ],
    // 生成定義が使う Aeneas の Vec・整数モデル自体が Classical.choice に依存する。
    allowedAxioms: ["propext", "Classical.choice", "Quot.sound"],
    source: "crates/nostos-graph/src/topology.rs",
    mutations: [
      {
        name: "enter-round",
        from: "round: 1,\n",
        to: "round: 2,\n",
        breaks: GRAPH_ENTERED,
        expect: [],
      },
      {
        name: "done-exit",
        from: "Some(Route::Exit) => Move::Halt,",
        to: "Some(Route::Exit) => Move::Sink,",
        breaks: ["done_at_exit_halts"],
        expect: [],
      },
      {
        name: "failed-route",
        from: "Some(target) => Move::Next(self.enter(target)),\n                // route が無ければ",
        to: "Some(_target) => Move::Halt,\n                // route が無ければ",
        breaks: ["failed_routes_next"],
        expect: [],
      },
      {
        name: "oneway-exit",
        from: "(Some(Route::Exit), _) => Move::Halt,",
        to: "(Some(Route::Exit), _) => Move::Sink,",
        breaks: ["oneway_at_exit_halts"],
        expect: [],
      },
      {
        name: "fan-out-skip",
        from: "i += 1;",
        to: "i += 2;",
        breaks: ["fan_out_spec", "oneway_ok_fans_out"],
        expect: [],
      },
      {
        name: "ceiling",
        from: "if cursor.round >= ceiling => Move::Halt",
        to: "if cursor.round > ceiling => Move::Halt",
        breaks: ["reborn_at_ceiling_halts"],
        expect: [],
      },
      {
        name: "resume-extra",
        from: "Some(c) => Some(c.saturating_add(extra_rounds)),",
        to: "Some(c) => Some(c.saturating_add(1)),",
        breaks: ["resumed_extends_ceiling", "resume_grants_exactly_extra_rounds"],
        expect: [],
      },
    ],
  },
];

type RunOptions = {
  cwd: string;
  capture?: boolean;
  check?: boolean;
  env?: Record<string, string | undefined>;
};

function run(args: string[], { cwd, capture = false, check = true, env = process.env }: RunOptions) {
  const result = Bun.spawnSync(args, {
    cwd,
    env,
    stdout: capture ? "pipe" : "inherit",
    stderr: capture ? "pipe" : "inherit",
  });
  const output = capture ? (result.stdout?.toString() ?? "") + (result.stderr?.toString() ?? "") : "";
  if (result.signalCode || (check && !result.success)) {
    throw new Error(`Command failed (${result.signalCode ?? result.exitCode}): ${args.join(" ")}\n${output}`);
  }
  return { exitCode: result.exitCode, output };
}

function withTempDir(prefix: string, action: (directory: string) => void) {
  const directory = mkdtempSync(prefix);
  try {
    action(directory);
  } finally {
    rmSync(directory, { recursive: true, force: true });
  }
}

function checkTools() {
  const versions: [string[], string][] = [
    [[join(TOOLS, "aeneas"), "-version"], AENEAS_VERSION],
    [[join(TOOLS, "charon"), "version"], CHARON_VERSION],
    [[join(TOOLS, "charon"), "toolchain-version"], RUST_TOOLCHAIN],
  ];
  for (const [command, expected] of versions) {
    const actual = run(command, { cwd: PROOF, capture: true }).output.trim();
    if (actual !== expected) {
      throw new Error(`Tool version mismatch: ${JSON.stringify(actual)}; expected ${JSON.stringify(expected)}`);
    }
  }
  const manifest: { packages: { name: string; rev: string }[] } =
    JSON.parse(readFileSync(join(PROOF, "lake-manifest.json"), "utf8"));
  const dependency = manifest.packages.find((entry) => entry.name === "aeneas");
  if (dependency?.rev !== AENEAS_REV) {
    throw new Error("Aeneas executable and Lean dependency must use the same revision");
  }
}

function extract(target: Target, sourceRoot: string, proofRoot: string) {
  const cache = join(proofRoot, ".lake");
  mkdirSync(cache, { recursive: true });
  const llbc = join(cache, `${target.llbc}.llbc`);
  // 古い抽出結果を再利用して成功したことにしない。
  rmSync(llbc, { force: true });
  run([
    join(TOOLS, "charon"), "cargo", "--preset=aeneas", "--sysroot", "default",
    ...target.startFrom.flatMap((item) => ["--start-from", item]),
    "--dest-file", llbc, "--", "--manifest-path", target.manifest, "--lib",
  ], { cwd: sourceRoot, env: { ...process.env, CARGO_TARGET_DIR: join(cache, "rust-target") } });
  if (!statSync(llbc, { throwIfNoEntry: false })?.isFile()) {
    throw new Error(`Charon did not produce fresh LLBC for ${target.name}`);
  }
  withTempDir(join(cache, "extract-"), (generated) => {
    run([
      join(TOOLS, "aeneas"), "-backend", "lean", "-namespace", target.namespace,
      "-dest", generated, "-use-lean-modules", "false", "-abort-on-error",
      "-warnings-as-errors", "-no-progress-bar", llbc,
    ], { cwd: sourceRoot });
    // 今回の出力だけを採用する。生成されなければ copyFileSync が失敗する。
    copyFileSync(join(generated, `${target.module}.lean`), join(proofRoot, `${target.module}.lean`));
  });
}

function prove(target: Target, proofRoot: string, display = true) {
  // 生成定義をビルドした上で、手書きの証明は毎回検査する。
  run(["lake", "build", target.module], { cwd: proofRoot });
  const result = run(
    ["lake", "env", "lean", "-DwarningAsError=true", target.proof],
    { cwd: proofRoot, capture: true, check: false },
  );
  if (display) process.stdout.write(result.output);
  return result;
}

function proofAxioms(target: Target, output: string, theorem: string) {
  const name = `${target.proofNamespace}.${theorem}`.replaceAll(".", "\\.");
  const match = output.match(new RegExp(`'${name}' depends on axioms: \\[([^\\]]*)\\]`));
  if (!match) {
    throw new Error(`Missing axiom report for ${theorem}`);
  }
  return match[1].split(",").map((axiom) => axiom.trim()).filter(Boolean);
}

function checkAxioms(target: Target, output: string, theorems: readonly string[] = target.theorems) {
  const allowed = new Set(target.allowedAxioms);
  for (const theorem of theorems) {
    const axioms = proofAxioms(target, output, theorem);
    if (axioms.some((name) => !allowed.has(name))) {
      throw new Error(`Unexpected proof assumptions for ${theorem}: ${axioms.join(", ")}`);
    }
  }
}

function mutationTest(target: Target) {
  const sourceFile = join(REPO, target.source);
  const generatedFile = join(PROOF, `${target.module}.lean`);
  const originalSource = readFileSync(sourceFile);
  const originalGenerated = readFileSync(generatedFile);
  withTempDir(join(tmpdir(), "nostos-rust-mutation-"), (root) => {
    for (const name of ["Cargo.toml", "rust-toolchain.toml"]) {
      copyFileSync(join(REPO, name), join(root, name));
    }
    cpSync(join(REPO, "crates"), join(root, "crates"), { recursive: true, dereference: true });
    const source = join(root, target.source);
    const trial = join(root, "proof");
    mkdirSync(trial);
    for (const name of ["lakefile.toml", "lake-manifest.json", "lean-toolchain", target.proof]) {
      copyFileSync(join(PROOF, name), join(trial, name));
    }
    mkdirSync(join(trial, ".lake"));
    // 依存ライブラリだけを共有し、生成定義と証明のビルド成果物は隔離する。
    symlinkSync(join(PROOF, ".lake/packages"), join(trial, ".lake/packages"), "dir");
    for (const mutation of target.mutations) {
      // 毎回、正しい元ソースから一箇所だけを壊す。
      const text = originalSource.toString();
      if (text.split(mutation.from).length - 1 !== 1) {
        throw new Error(`Mutation target changed for ${mutation.name}; review the mutation test`);
      }
      writeFileSync(source, text.replace(mutation.from, mutation.to));
      console.log(`MUTATION: testing an intentionally broken temporary copy (${target.name}: ${mutation.name})`);
      extract(target, root, trial);
      if (readFileSync(join(trial, `${target.module}.lean`)).equals(originalGenerated)) {
        throw new Error(`Rust mutation ${mutation.name} did not reach the generated Lean definition`);
      }
      const result = prove(target, trial, false);
      const log = join(PROOF, `.lake/mutation-${target.name}-${mutation.name}.log`);
      writeFileSync(log, result.output);
      const expectedFailure = [`${target.proof}:`, ...mutation.expect]
        .every((part) => result.output.includes(part));
      const broken = mutation.breaks.every((theorem) =>
        proofAxioms(target, result.output, theorem).includes("sorryAx"));
      if (result.exitCode !== 1 || !expectedFailure || !broken) {
        throw new Error(`Expected a proof failure for ${mutation.name}, not a tool failure; see ${log}`);
      }
      // 対象外の証明は成功したままでなければならない。
      checkAxioms(target, result.output, target.theorems.filter((theorem) => !mutation.breaks.includes(theorem)));
      console.log(`PASS: intentionally broken ${mutation.name} was rejected (log: ${log})`);
    }
  });
  if (!readFileSync(sourceFile).equals(originalSource) || !readFileSync(generatedFile).equals(originalGenerated)) {
    throw new Error("Mutation test changed the original source or generated definition");
  }
  console.log(`PASS: all ${target.mutations.length} intentionally broken copies of ${target.name} were rejected; original files are unchanged`);
}

function main() {
  const { values } = parseArgs({
    args: Bun.argv.slice(2),
    options: {
      "mutation-test": { type: "boolean" },
      help: { type: "boolean", short: "h" },
    },
    strict: true,
    allowPositionals: false,
  });
  if (values.help) {
    console.log("Usage: bun formal/aeneas/check.ts [--mutation-test]\n実ソースを再生成して証明する。--mutation-test は一時コピーだけを壊す。");
    return;
  }
  checkTools();
  for (const target of TARGETS) {
    extract(target, REPO, PROOF);
    const result = prove(target, PROOF);
    if (result.exitCode !== 0) {
      throw new Error(`Lean proof failed for ${target.name} (exit ${result.exitCode})`);
    }
    checkAxioms(target, result.output);
    console.log(`PASS: current Rust matches all ${target.theorems.length} ${target.name} specifications (${target.theorems.join(", ")})`);
  }
  if (values["mutation-test"]) {
    for (const target of TARGETS) mutationTest(target);
  }
}

try {
  main();
} catch (error) {
  console.error(error instanceof Error ? error.message : String(error));
  process.exitCode = 1;
}
