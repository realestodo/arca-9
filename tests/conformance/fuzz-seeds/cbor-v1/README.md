# Canonical CBOR v1 adversarial seeds

Each `.hex` file contains one raw CBOR input encoded as lowercase hexadecimal
text for reviewability. Stable unit tests decode the hex to raw bytes before
passing it to the bounded decoder. Future fuzz targets must mutate those raw
bytes, not the ASCII hex representation.

Invalid and over-budget seeds cover hostile declared lengths, excessive nesting
and breadth, invalid UTF-8, non-shortest integers, unordered map keys, and
trailing values. `canonical-map.hex` is the accepted control and must re-encode
byte-identically after bounded canonical decoding.
