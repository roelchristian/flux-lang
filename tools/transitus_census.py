"""T.01: check the declared owners of the transition surfaces, never run Flux."""
import argparse
import collections
import json
from pathlib import Path
import re
import sys

ROOT = Path(__file__).resolve().parents[1]
MANIFEST = Path("docs/transitus-census.tsv")
OWNERS = {"vm-owned", "native-owned", "mixed", "unsupported"}
# Bound the inventory to authoritative types, not their textual usages. Changing
# a type's name/path fails the gate rather than silently emptying a family.
ENUMS = {
    "hir": ("src/compiler/hir/node.rs", "ExprKind Target Step Pattern ValuePatternKind Literal"),
    "operation": ("src/core/operation.rs", "CoreOp Operation"),
    "value": ("src/runtime/value/mod.rs", "V Function Action ActionFlavor"),
    "continuation": ("src/runtime/engine/continuatio.rs", "Step Stage Resumed"),
    "effects": ("src/runtime/engine/contexts.rs", "Operation ContinuationPolicy Cursor Pending ActionStep Demand AfterReturn ContextStep"),
    "context_vm": ("src/runtime/engine/scalar_vm/context_action.rs", "Child"),
    "control": ("src/runtime/engine/control.rs", "Control"),
    "eval": ("src/runtime/engine/execution.rs", "Evaluation"),
    "vm": ("src/runtime/engine/scalar_vm.rs", "FoldDispatch Return ReturnEntry Scratch"),
    "root": ("src/runtime/engine/scalar_vm.rs", "RootExecution"),
    "image": ("src/compiler/hir/executable.rs", "Entry Origin Callee Binding Instruction Construct ControlEdge Aggregate Part Capture ActionInstruction Ty"),
    "startup": ("src/compiler/hir/executable/startup.rs", "StartupClaim Install StartupStep"),
    "actio": ("src/runtime/engine/scalar_vm/actio.rs", "ForceSlots"),
    "kernel": ("src/compiler/hir/kernel_call.rs", "KernelFamily"),
    "native_callable": ("src/compiler/hir/executable/native_callable.rs", "NativeCallableContract"),
    "native_demand": ("src/runtime/engine/scalar_vm/native_demand.rs", "NativeFamily NativePending NativeStep NativeCallable"),
    "sequence_reduction": ("src/runtime/engine/scalar_vm/sequence_reduction_demand.rs", "ReductionOutput"),
    "dyadic_demand": ("src/runtime/engine/scalar_vm/dyadic_demand.rs", "DyadicStage DyadicReturn"),
    "tuple_call": ("src/compiler/hir/executable/tuple_call.rs", "TuplePlan"),
    "sort_demand": ("src/runtime/engine/scalar_vm/sort_demand.rs", "SortStep"),
    "query_demand": ("src/runtime/relational/query/demand.rs", "Protocol Visit Step"),
    "join_demand": ("src/stdlib/joins/pairs/cursor.rs", "JoinStep Stage"),
    "seeded": ("src/compiler/hir/kernel_call/seeded.rs", "SeededMode"),
    "stream": ("src/stdlib/streams.rs", "Kind Step State Pull PullStep CollectStep CollectArguments UnsupportedStreamSource"),
    "query": ("src/runtime/relational/query/mod.rs", "Plan"),
    "repl": ("src/cli/repl/session.rs", "Expression"),
}
# Discover *all* public functions in these modules, including non-executing
# surfaces. Do not use a run*/view* allowlist that misses differently named APIs.
APIS = {
    "host": "src/runtime/engine/host.rs",
    "prepared": "src/compiler/driver.rs",
    "source": "src/api/source.rs",
    "path": "src/api/path.rs",
    "eval": "src/api/eval.rs",
    "session": "src/cli/repl/session.rs",
}
# Non-lifetime generics need an explicit reviewed source identity. These
# headers describe existing state, not new variants or execution ownership.
GENERIC_HEADERS = {
    "continuation.Step": ("<", "O", "=", "(", ")", ">"),
    "continuation.Resumed": ("<", "O", "=", "(", ")", ">"),
    "vm.Scratch": ("<", "'", "a", ",", "T", ">"),
}

IDENT = r"[A-Za-z_][A-Za-z_0-9]*"
# The bounded grammar below recognizes Rust enum item headers and skips opaque
# balanced payloads. Unknown variant syntax is a failure, not an omitted row.
TOKEN = re.compile(r'//[^\n]*|/\*|\*/|(?:b?r)(#*)"(.*?)"\1|"(?:\\.|[^"\\])*"|'
                   r"'(?:\\.|[^'\\\n])'|[A-Za-z_][A-Za-z_0-9]*|\S", re.S)


def tokens(source):
    out = []
    pos = 0
    while match := TOKEN.search(source, pos):
        word = match[0]
        pos = match.end()
        if word == "/*":
            depth = 1
            for comment in re.finditer(r"/\*|\*/", source[pos:]):
                depth += 1 if comment[0] == "/*" else -1
                if not depth:
                    pos += comment.end()
                    break
            else:
                raise ValueError("unterminated Rust block comment")
        elif not word.startswith("//"):
            out.append(word)
    return out


def balanced(ts, at):
    pairs = {"(": ")", "[": "]", "{": "}"}
    stack = [pairs[ts[at]]]
    i = at + 1
    while stack and i < len(ts):
        token = ts[i]
        i += 1
        if token in pairs:
            stack.append(pairs[token])
        elif token in pairs.values() and token != stack.pop():
            raise ValueError("mismatched item delimiters")
    if stack:
        raise ValueError("unclosed item delimiters")
    return i


def enum_body(ts, at, identity):
    """Skip only reviewed headers or simple, unbounded lifetime lists."""
    if ts[at:at+1] != ["<"]:
        return at
    if header := GENERIC_HEADERS.get(identity):
        end = at + len(header)
        if tuple(ts[at:end]) != header:
            raise ValueError(f"unsupported generic header in {identity}")
        return end

    i = at + 1
    while ts[i:i+1] == ["'"] and i + 1 < len(ts) and re.fullmatch(IDENT, ts[i+1]):
        i += 2
        if ts[i:i+1] == [">"]:
            return i + 1
        if ts[i:i+1] != [","]:
            break
        i += 1
        if ts[i:i+1] == [">"]:
            return i + 1
    raise ValueError(f"unsupported generic header in {identity}")


def variants(ts, name, identity=None):
    starts = [i for i in range(len(ts)-1) if ts[i:i+2] == ["enum", name]]
    if len(starts) != 1:
        raise ValueError(f"expected exactly one enum {name}, found {len(starts)}")
    identity = identity or name
    i = enum_body(ts, starts[0] + 2, identity)
    if ts[i:i+1] != ["{"]:
        raise ValueError(f"unsupported enum header in {identity}")
    end = balanced(ts, i) - 1
    i += 1
    result = []
    while i < end:
        while ts[i:i+2] == ["#", "["]:
            i = balanced(ts, i+1)
        variant = ts[i]
        if not re.fullmatch(IDENT, variant):
            raise ValueError(f"unsupported variant in {name}: {variant}")
        i += 1
        if ts[i] in ("(", "{"):
            i = balanced(ts, i)
        if i != end and ts[i] != ",":
            raise ValueError(f"unsupported enum syntax after {name}::{variant}: {ts[i]}")
        result.append(variant)
        i += i != end
    return unique(result, name)


def unique(values, label):
    values = list(values)
    if not values or len(values) != len(set(values)):
        raise ValueError(f"empty or duplicate names in {label}")
    return set(values)


def inventory(root):
    data = {}
    for family, (path, names) in ENUMS.items():
        ts = tokens((root / path).read_text())
        for name in names.split():
            identity = f"{family}.{name}"
            data[identity] = variants(ts, name, identity)
    for mod, path in APIS.items():
        # Public items in these modules have unique names. Match item headers
        # on token boundaries, not marker strings/comments/examples.
        ts = tokens((root / path).read_text())
        items = []
        for i, token in enumerate(ts):
            if token != "pub":
                continue
            j = balanced(ts, i+1) if ts[i+1] == "(" else i+1
            while ts[j] in ("const", "async", "unsafe"):
                j += 1
            if ts[j] == "fn":
                items.append(ts[j+1])
        data[f"api.{mod}"] = unique(items, mod)
    # Named CLI modes; default script/repl also have independent source anchors.
    source = (root / "src/cli/commands.rs").read_text()
    ts = tokens(source)
    starts = [i for i in range(len(ts)-2) if ts[i:i+2] == ["const", "COMMANDS"]]
    if len(starts) != 1:
        raise ValueError("missing or duplicated CLI command catalogue")
    pos = ts.index("=", starts[0]) + 1
    if ts[pos:pos+2] != ["&", "["]:
        raise ValueError("unsupported CLI command catalogue")
    names = ts[pos+2:balanced(ts, pos+1)-1]
    if not all(re.fullmatch(r'"[\w-]+"', name) for name in names[::2]) or any(
            value != "," for value in names[1::2]):
        raise ValueError("unsupported CLI command entry")
    data["cli.commands"] = unique((n[1:-1] for n in names[::2]), "CLI")
    # These independent boundaries are not members of the named CLI command enum.
    anchors = {
        "entry": ("src/cli/commands.rs", {"file": '("run", Path::new(file))',
                                           "interactive": '[] => return execution_scope(backend, "repl", repl)',
                                           "named-repl": 'command == "repl" => return execution_scope(backend, "repl", repl)'}),
        "runtime": ("src/runtime/engine/host.rs", {"install-callables": "eval.define_fun(",
                   "initialize": "eval.eval(d.body, 0)", "evaluate-entry": "eval.eval(id, 0)",
                   "verified-startup": "initium::execute(&mut eval, image, &startup)",
                   "force-entry": "eval.execute(v, program.node(id).span)",
                   "force-closed-entry": "scalar_vm::run_closed_root_action(",
                   "run-scalar-entry": "scalar_vm::run(&mut eval, image, function, 0, (mark, 0))"}),
        "machine": ("src/runtime/engine/scalar_vm.rs", {"activation": "struct Activation {",
                    "return-frame": "struct Continuation {",
                    "return-order": "struct ReturnStack<",
                    "checked-call-handoff": "fn enter_checked_call(",
                    "block-return": "struct BlockReturn {",
                    "fold-callback-return": "fn finish_fold_callback("}),
        "executable-transfer": ("src/compiler/hir/executable/transfer.rs", {
                    "return-site": "fn return_site("}),
        "factory-force": ("src/compiler/hir/executable/action.rs", {
                    "local-producer": "fn factory_force("}),
    }
    for group, (path, markers) in anchors.items():
        text = (root / path).read_text()
        for name, marker in markers.items():
            if marker not in text:
                raise ValueError(f"lost {group} boundary {name}")
        data[f"boundary.{group}"] = set(markers)
    return data


def require_route_selection(root):
    """Tripwire on the reviewed selector, not a general control-flow proof."""
    def require(path, *snippets):
        ts = tokens((root / path).read_text())
        for snippet in snippets:
            required = tokens(snippet)
            if sum(ts[i:i+len(required)] == required for i in range(len(ts))) != 1:
                raise ValueError("review default/explicit route selection: " + snippet)

    require("src/runtime/backend.rs",
            "static REQUESTED: Cell<Option<Request>> = const { Cell::new(None) };",
            "scoped(Request::Explicit(self), run)",
            "if matches!(REQUESTED.get(), Some(Request::Explicit(_))) { return run(); }",
            "None => Self::Default,",
            'Self::Default if cfg!(feature = "vm-only-qualification") => Self::Vm,',
            "Self::Default => Self::Hir,",
            "matches!(self, Self::Vm | Self::Preview)")
    require("src/runtime/engine/scalar_vm.rs",
            "ExecutionBackend::during_registrum(enabled, run)",
            "if image.has_factory_forces() || image.has_dynamic_forces() || image.sites.iter()"
            ".any(|call| { matches!(call.callee, Callee::WithEvidence(_) | Callee::Indirect | Callee::NativePrefix(_) | Callee::Map(_) | Callee::NominalMethod(_) | Callee::NominalStructure(_) | Callee::StructuralFold(_) | Callee::OrderedTraversal(_) | Callee::WitnessedContext(_) | Callee::Sort(_) | Callee::WindowMap(_) | Callee::PartialContext(_) | Callee::SequenceApplicative(_) | Callee::DictionaryComprehension(_) | Callee::ContextTraversal(_) | Callee::Numerical(_) | Callee::Pairwise(_) | Callee::CellMap(_) | Callee::AxisReduction(_) | Callee::DerivedContraction(_) | Callee::MultiInput(_) | Callee::SeqBind(_) | Callee::Join(_) | Callee::Filter(_) | Callee::SequenceReduction(_) | Callee::Iterate(_) | Callee::RecordUpdate(_) | Callee::TableSelect(_) | Callee::TableReshape(_) | Callee::DistinctBy(_) | Callee::GroupSummary(_) | Callee::Group(_) | Callee::WindowColumn(_)) "
            "|| matches!(call.callee, Callee::Context(site) if site.is_dynamic_action()) "
            "|| matches!(call.callee, Callee::Stream(site) if site.generic) "
            "|| matches!(call.callee, Callee::Query(site) if site.generic) "
            "|| matches!(call.callee, Callee::StagedTuple(crate::hir::executable::TuplePlan::Saturating { .. } | crate::hir::executable::TuplePlan::StreamFold { .. } | crate::hir::executable::TuplePlan::Dynamic { .. } )) }) { return false; }",
            "if image.sites.iter().any(|call| { matches!(call.callee, Callee::Native(site)"
            " if (site.operation == CoreOp::ArrayForm && site.family == KernelFamily::Dense)"
            " || matches!(site.family, KernelFamily::OrdinaryDenseUnary | KernelFamily::ExactRootRead | KernelFamily::HostConstructor)"
            " || matches!(site.operation, CoreOp::RecPath | CoreOp::RecSet)) }) { return false; }"
            " let mut needs_context = false;",
            ".filter(|image| backend != ExecutionBackend::Preview || in_legacy_action_preview(image))")
    require("src/cli/config.rs",
            'if let Some(backend) = explicit { return Ok(backend); } '
            'if let Some(value) = setting("FLUX_BACKEND")?',
            'if std::env::var_os("FLUX_REGISTRUM").is_some_and(|value| value == "1") '
            '{ return Ok(ExecutionBackend::Preview); }',
            "Ok(ExecutionBackend::Default) }",
            "backend.during(run)")
    require("src/runtime/engine/host.rs",
            "let backend = ExecutionBackend::selected();",
            '#[cfg(feature = "vm-only-qualification")] '
            'if backend != ExecutionBackend::Vm { return Err(error(entry_span, '
            '"VM-only qualification build requires the VM backend; HIR and Preview are unavailable", )); }',
            "if backend == ExecutionBackend::Vm { options.validate().map_err(Control::Fatal)?; "
            "if token.is_some_and(CancellationToken::is_cancelled) { "
            "return Err(error(entry_span, cancellation::CANCELLED)); } } "
            "let admission_start = (phases.is_some() && backend.requests_vm()).then(Instant::now); "
            "let ir",
            "let vm_plan = if backend == ExecutionBackend::Vm { "
            "super::scalar_vm::explicit_plan(ir, entry_span)? } else { None };",
            "let preview = if backend == ExecutionBackend::Preview { "
            "super::scalar_vm::admit(program, backend)? } else { None };",
            "if let (None, RootExecution::Reference(entry)) = (unsupported, root)",
            "if let Some((span, reason)) = unsupported { return Err(error(span, reason)); } "
            "if let Some(plan) = &vm_plan { plan.remember(); }")
    require("src/runtime/engine/scalar_vm/executable_cache.rs",
            "impl Clone for VmPlanCache { fn clone(&self) -> Self { Self::default() } }",
            "Rc::ptr_eq(&plan.generation, generation)")
    require("src/compiler/hir/validate/mod.rs",
            "pub fn validate(p: &HirProgram) -> Result<(), Error> { p.vm_plan.clear();")
    require("src/runtime/engine/execution.rs",
            'if self.backend == crate::ExecutionBackend::Vm { return Err(invariant('
            'self.p.node(id).span, "VM backend refused reference evaluator entry", )); }',
            'if self.backend == crate::ExecutionBackend::Vm { return Err(invariant('
            'span, "VM backend refused reference action execution", )); }')
    # This is a source drift tripwire, not an alternative to compiling and
    # executing the isolation artifact, including its injected-bridge test.
    for header in (
            "pub(in crate::hir_eval) fn eval(&mut self, mut id: ExprId, mut env: usize)",
            "fn eval_kind(", "fn eval_native_call(", "fn eval_scalar_lift(",
            "fn eval_owned_operands(", "fn eval_application_call(", "fn dispatch_call(",
            "fn eval_noncall(", "fn block(", "fn block_in(", "fn prepare_block(",
            "fn execute_action(&mut self, v: V, span: Span)"):
        require("src/runtime/engine/execution.rs",
                '#[cfg(not(feature = "vm-only-qualification"))] ' + header)


def require_host_leaf(root):
    """Pin the reviewed closed allowlist, types, guard and adapter."""
    arms = (
        "CoreOp::SysPid if node.ty == Type::Prim(Prim::N) => HostCapability::ProcessId,",
        "CoreOp::SysArgs if matches!(&node.ty, Type::Seq(item) if **item == Type::Prim(Prim::S)) "
        "=> { HostCapability::Arguments }",
        'CoreOp::ClockNow if matches!(&node.ty, Type::Result(ok, failure) '
        'if **ok == Type::Prim(Prim::Z) && matches!(failure.as_ref(), Type::Nominal(owner) '
        'if owner.name == "ioerr" && Some(owner.id) == crate::standard_errors::owner_id("ioerr"))) '
        '=> { HostCapability::Clock }',
    )
    for path, reviewed in (
        ("src/compiler/hir/executable/host_leaf.rs", (
            "let guard = match operation { " + " ".join(arms) + " _ => return None, };",
            "let ExprKind::Call(Target::Builtin(operation), args) = &action.kind",
            "let effect = operation.native_host_effect()?;",
            "effect.guard != guard",
            "builtin.arity != 0 || !args.is_empty() || !effect.complete",
            "matches!(&action.ty, Type::Action(result) if **result == node.ty)",
            'Some(Operation::Builtin(name)) if name == "!"',
            "Some(Operation::Builtin(name)) if name == builtin.canonical",
        )),
        ("src/runtime/engine/host_leaf.rs", (
            "Action::Library(op, args) if *op == site.operation && args.is_empty()",
            "eval.before_force(span)?;",
            "effects::apply_action(action, eval, span) .or_else(|| native::apply_action(action, eval, span))",
            "Action::Context(_) | Action::Block { .. } | Action::DataFold(_) => return None,",
            "operation.native_host_effect().filter(|effect| effect.complete)",
            "crate::hir_eval::cancellation::checkpoint(span)?;",
        )),
    ):
        ts = tokens((root / path).read_text())
        for snippet in reviewed:
            pattern = tokens(snippet)
            if sum(ts[i:i+len(pattern)] == pattern for i in range(len(ts))) != 1:
                raise ValueError(f"review guarded host leaf identity or adapter: {path}: {snippet}")
    return {arm.split()[0].removeprefix("CoreOp::") for arm in arms}


def declared_scalar_ops(root):
    """Reconcile the opt-in scalar allowlist, even when CoreOp is unchanged."""
    ts = tokens((root / "src/compiler/hir/executable.rs").read_text())
    matches = [i for i in range(len(ts)-2) if ts[i:i+2] == ["fn", "scalar_kernel"]]
    if len(matches) != 1:
        raise ValueError("expected one scalar_kernel")
    j = ts.index("{", matches[0])
    body = ts[j+1:balanced(ts, j)-1]
    start = ["use", "CoreOp", ":", ":", "*", ";", "matches", "!", "(", "op", ","]
    if body[:len(start)] != start or body[-1:] != [")"]:
        raise ValueError("review revised scalar kernel selector")
    arms = body[len(start):-1]
    if any(value != "|" for value in arms[1::2]) or not all(
            re.fullmatch(IDENT, name) for name in arms[::2]):
        raise ValueError("review revised scalar kernel alternatives")
    return unique(arms[::2], "scalar kernel alternatives")


def declared_native_ops(root):
    """Identity check only: value restrictions still belong to native admission."""
    ts = tokens((root / "src/compiler/hir/kernel_call.rs").read_text())
    starts = [i for i in range(len(ts)-3) if ts[i:i+3] == ["match", "operation", "{"]]
    if len(starts) != 1:
        raise ValueError("review revised native kernel admission")
    j = starts[0]+2
    body = ts[j+1:balanced(ts, j)-1]
    deny = ["_", "=", ">", "return", "None"]
    if body[-1:] == [","]:
        body.pop()
    if body[-len(deny):] != deny:
        raise ValueError("review native default: unlisted operations must decline")
    body = body[:-len(deny)]
    families = {}
    while body:
        ids = []
        while True:
            if body[:3] != ["CoreOp", ":", ":"] or not re.fullmatch(IDENT, body[3]):
                raise ValueError("review native admission patterns")
            ids.append(body[3])
            body = body[4:]
            if body[:1] != ["|"]:
                break
            body = body[1:]
        if body[:2] != ["=", ">"]:
            raise ValueError("review native admission guard")
        body = body[2:]
        block = body[:1] == ["{"]
        body = body[int(block):]
        if body[:3] != ["KernelFamily", ":", ":"] or not re.fullmatch(IDENT, body[3]):
            raise ValueError("review native family selector")
        family = body[3]
        for name in ids:
            if name in families:
                raise ValueError(f"duplicate native kernel alternative: {name}")
            families[name] = family
        body = body[4:]
        if block:
            if body[:1] != ["}"]:
                raise ValueError("review native family block")
            body = body[1:]
        if body[:1] == [","]:
            body = body[1:]
        elif not block:
            raise ValueError("review native family separator")
    return families


def check(root, manifest=None):
    actual = inventory(root)
    require_route_selection(root)
    host_leaf = require_host_leaf(root)
    policies, rows = {}, {}
    for num, text in enumerate((manifest or root / MANIFEST).read_text().splitlines(), 1):
        if not text or text.startswith("#"):
            continue
        parts = text.split("\t")
        if parts[0] == "policy":
            if len(parts) != 6:
                raise ValueError(f"malformed policy at line {num}")
            _, key, owner, domain, path, anchor = parts
            if key in policies or owner not in OWNERS or not domain or not anchor:
                raise ValueError(f"invalid/duplicate policy at line {num}")
            if anchor not in (root / path).read_text():
                raise ValueError(f"lost evidence {key}: {path}: {anchor}")
            policies[key] = dict(owner=owner, domain=domain, evidence=f"{path}: {anchor}")
        elif len(parts) == 3:
            family, key, ids = parts
            for name in ids.split():
                if (family, name) in rows:
                    raise ValueError(f"duplicate declaration {family}::{name}")
                rows[family, name] = key
        else:
            raise ValueError(f"malformed row at line {num}")
    expected = {(family, name) for family, members in actual.items() for name in members}
    missing, retired = expected - rows.keys(), rows.keys() - expected
    if missing or retired:
        render = lambda entries: ", ".join("::".join(pair) for pair in sorted(entries))
        raise ValueError(f"unclassified: {render(missing)}; no longer present: {render(retired)}")
    def checked_ids(policy):
        return {name for (family, name), category in rows.items()
                if family == "operation.CoreOp" and category == policy}

    if checked_ids("guarded-host-leaf") != host_leaf:
        raise ValueError("guarded host leaf census differs from the reviewed allowlist")
    scalar = declared_scalar_ops(root)
    if checked_ids("scalar-payload") != scalar:
        raise ValueError(f"scalar-payload eligibility identities changed: {sorted(checked_ids('scalar-payload') ^ scalar)}")
    native = declared_native_ops(root)
    reviewed_native = checked_ids("native-site") | checked_ids("closed-optional")
    if reviewed_native != native.keys():
        raise ValueError(f"native-site eligibility identities changed: {sorted(reviewed_native ^ native.keys())}")
    reviewed_optional = checked_ids("closed-optional")
    optional = {name for name, family in native.items() if family == "ClosedOptional"}
    if reviewed_optional != optional:
        raise ValueError(f"closed-optional eligibility identities changed: {sorted(reviewed_optional ^ optional)}")
    if set(rows.values()) != set(policies):
        raise ValueError("unresolved or unused policy")
    return [{"family": family, "name": name, "policy": policy, **policies[policy]}
            for (family, name), policy in sorted(rows.items())]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--json", action="store_true", help="emit every row and its ownership domain")
    args = parser.parse_args()
    try:
        rows = check(ROOT)
    except (ValueError, OSError, IndexError) as error:
        sys.exit(f"transitus census: {error}")
    if args.json:
        print(json.dumps(rows, indent=2))
    else:
        counts = collections.Counter(row["owner"] for row in rows)
        print(f"{len(rows)} declared constructs; " + ", ".join(f"{k}={v}" for k, v in sorted(counts.items())))
        print("Ownership is scoped to each stated domain; this inventory does not authorize cutover.")


if __name__ == "__main__":
    main()
