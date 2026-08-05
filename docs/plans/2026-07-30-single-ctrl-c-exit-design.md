# Single Ctrl-C Exit Design

## Goal

One `Ctrl-C` is the complete exit command for the active research session.
The operator must never need to press it twice and must never wait through a
90–120 second launcher grace period.

This is runtime state planning. It does not change Alpha rules, Paper rules,
research sampling, settlement semantics, or any fitted model.

## Confirmed Root Cause

The Python signal proxy starts the launcher in a separate session, forwards
only the first terminal signal, and discards every later signal. Each Bash
cleanup path then ignores `INT`, `TERM`, and `HUP` while it waits as long as
70–100 seconds for direct children. The proxy adds a separate 120-second
deadline.

The result is a cancellation protocol that requires no second input by design
but gives the operator no way to end the wait. It presents as an unresponsive
terminal.

## Ownership

Remove the Python signal proxy from every public launcher. The foreground
public Bash launcher owns the terminal signal directly.

Nested launchers continue to own only the PIDs they start. They do not scan or
terminate an overlapping process tree during normal shutdown.

## Exit Transition

The first `Ctrl-C` performs one transition from `running` to `stopping`:

1. Disable supervisor restart immediately.
2. Send `TERM` to every direct child before waiting for any child.
3. Give each direct child one short, shared reap deadline.
4. Force-stop named survivors automatically at that deadline.
5. Reap children and return control to the terminal with status 130.

There is no second-press state and no signal-proxy deadline. The short internal
deadline exists only to let the Rust services finish the shutdown work they
already perform on `TERM`; it is not exposed as an operator confirmation step.

## Process Tree Helper

Normal launchers use only direct-child operations:

- request stop;
- poll all owned direct children against one shared deadline;
- force-stop named survivors;
- reap each owned child.

`process_tree_snapshot` and `stop_process_tree` are retained only for explicit
legacy/emergency cleanup code and tests. They are not part of the normal
Ctrl-C path.

## Verification

Real-process tests must prove:

- one `SIGINT` exits a nested owner without any second signal;
- the total exit time is bounded by the single shared deadline, not multiplied
  by the number of children or launcher layers;
- all direct children receive `TERM` concurrently;
- automatic escalation removes a child that ignores `TERM`;
- no Python signal proxy appears in public launchers;
- no managed test descendant survives.
