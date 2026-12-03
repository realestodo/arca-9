# ADR-0006: Semantic Commands Above Replicated Operations

Status: Accepted

Amended in part by: ADR-0019 (Native C ABI v1.2 host commands), ADR-0022 (generic component commands and derived identities), and ADR-0024 (inline atom, closed mark, and comment commands).

## Decision

Public SDKs and component renderers submit semantic commands. Only the runtime lowers them into low-level operations.

## Consequences

The internal algorithm can evolve without breaking editor integrations. Component authors do not manipulate causal identifiers.
