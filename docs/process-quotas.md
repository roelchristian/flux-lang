# Mensura Hostis: Linux process quotas

Flux's runtime limits and Linux process limits answer different questions:

| Layer | What it measures or restricts | What it does not guarantee |
| --- | --- | --- |
| Flux logical work and representation limits | Deterministic admission, including work and exact-number size | A duration or CPU budget |
| Flux tracked memory and wire budgets | Tracked allocations and admitted script I/O | RSS, all native allocations, or all process output |
| Host grants | Authority for checked external Flux operations | OS isolation for the interpreter |
| Optional Linux runner | Per-process CPU and virtual address space, supervisor wall deadline, captured stdout and stderr | Aggregate process-tree or RSS accounting, file/network isolation, or rollback |

For trusted batch scripts, run with Python 3.10 or newer on Linux:

```sh
python3 tools/flux_quota.py --flux target/release/flux \
  --wall-seconds 10 --cpu-seconds 5 --address-mib 512 \
  --output-bytes 1048576 examples/basics/hello.flx
```

The command above shows the defaults. Put runner options before the script
and script arguments after it. The runner inherits the environment, disables
script stdin, captures both output streams, and emits their bounded byte
prefixes at completion; it does not preserve interleaving between streams.
The output limit is combined and excludes the runner's own diagnostic.
`FLUX_MAX_WORK` and other Flux runtime limits still apply independently.

The runner sets Linux `RLIMIT_CPU` (hard limit one second above the
configured soft limit unless an inherited bound is tighter), `RLIMIT_AS`
(virtual address space, not RSS), and disables core dumps before executing
Flux. It never raises inherited limits. A quota can prevent a script from
starting. A child that exits normally keeps its exit status, and a signal
becomes 128 plus its number without guessing what caused it. Supervisor
wall or output exhaustion produces a diagnostic and status 124 or 125,
respectively. Status 125 also covers setup failures; a supervisor interrupted by
SIGINT or SIGTERM reports 130 or 143. Status alone is not a unique diagnosis.

On a wall, output, or supervisor interruption stop, the runner sends SIGKILL to the child process
group and bounds its wait. A kernel-blocked child may not exit immediately.
These quotas do not provide confinement or guarantee cleanup of unrelated
or detached processes, and completed effects are not rolled back. For
untrusted scripts use OS isolation with deliberately restricted permissions.
