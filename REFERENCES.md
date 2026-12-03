# Primary References

These references inform design decisions; the project owns its implementation, protocol and conformance suite.

## Collaborative text ordering

- Matthew Weidner and Martin Kleppmann, **The Art of the Fugue: Minimizing Interleaving in Collaborative Text Editing**. IEEE Transactions on Parallel and Distributed Systems, 2023.
  https://arxiv.org/abs/2305.00583

  Used for the maximal non-interleaving requirement and RText v1 logical sibling ordering.

- Joseph Gentle and Martin Kleppmann, **Collaborative Text Editing with Eg-walker: Better, Faster, Smaller**. EuroSys 2025.
  https://arxiv.org/abs/2409.14252

  Used as evidence that an event graph can be separated from temporary merge structures and as a future optimization direction. RText v1 does not claim to implement Eg-walker.

## Rich text

- Geoffrey Litt, Sarah Lim, Martin Kleppmann and Peter van Hardenberg, **Peritext: A CRDT for Collaborative Rich Text Editing**. PACM HCI, 2022.
  https://www.inkandswitch.com/peritext/static/cscw-publication.pdf

  Used for the external-span model, stable formatting boundaries and intent-focused test scenarios.

## Replicated trees

- Martin Kleppmann, Dominic P. Mulligan, Victor B. F. Gomes and Alastair R. Beresford, **A Highly-Available Move Operation for Replicated Trees**. IEEE TPDS, 2022.
  https://martin.kleppmann.com/papers/move-op.pdf

  Used to scope the complexity of component moves and cycle prevention. Full movable-tree semantics are deferred beyond the MVP.

## Binary encoding

- C. Bormann and P. Hoffman, **RFC 8949: Concise Binary Object Representation (CBOR)**. IETF Internet Standard, 2020.
  https://www.rfc-editor.org/rfc/rfc8949

  Used for the deterministic binary encoding profile.
