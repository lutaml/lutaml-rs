"""Python bindings for the LutaML Rust engine.

The native extension is compiled from the ``lutaml-rs`` crate (see
``ext/python``). ``validate_bundle`` and ``Record`` mirror the Ruby binding's
contract surface; ``validate_portable``, ``write_portable`` and
``PortableBundle`` load and validate portable-v2 LML/declaration documents
through the shared Rust loader; ``model_names``, ``generate_models`` and
``generate_json_codecs`` expose the Rust code generator.

The surface is additive. Plan-engine entry points (hydration and emission over
the compiled plan wire) will be added alongside these names rather than
replacing them.
"""
from ._lutaml_native import (
    Graph,
    GraphError,
    LutamlError,
    NodeView,
    PortableBundle,
    Record,
    __version__,
    capabilities,
    from_neutral,
    generate_json_codecs,
    generate_models,
    model_names,
    to_neutral,
    validate_bundle,
    validate_portable,
    write_portable,
)

__all__ = [
    "Graph",
    "GraphError",
    "LutamlError",
    "NodeView",
    "PortableBundle",
    "Record",
    "__version__",
    "capabilities",
    "from_neutral",
    "generate_json_codecs",
    "generate_models",
    "model_names",
    "to_neutral",
    "validate_bundle",
    "validate_portable",
    "write_portable",
]
