#!/usr/bin/env python3
"""Select the unique native dynamic library from Cargo JSON build messages."""

import json
import pathlib
import sys

suffix = ".dylib" if sys.platform == "darwin" else ".so"
artifacts = set()
with open(sys.argv[1], encoding="utf-8") as messages:
    for line in messages:
        message = json.loads(line)
        target = message.get("target", {})
        if message.get("reason") != "compiler-artifact" or target.get("name") != "collab_ffi":
            continue
        for filename in message.get("filenames", []):
            path = pathlib.Path(filename)
            if path.name == "libcollab_ffi" + suffix:
                artifacts.add(path.resolve())
if len(artifacts) != 1:
    sys.exit(f"expected one collab_ffi {suffix} artifact, found {len(artifacts)}: {sorted(map(str, artifacts))}")
artifact = next(iter(artifacts))
if not artifact.is_file():
    sys.exit(f"Cargo artifact does not exist: {artifact}")
print(artifact)
