"""Python bindings for the LutaML Rust engine.

The native extension is compiled from the ``lutaml-rs`` crate (see
``ext/python``). ``validate_bundle`` and ``Record`` mirror the Ruby binding's
contract surface; ``validate_portable``, ``write_portable`` and
``PortableBundle`` load and validate portable-v2 LML/declaration documents
through the shared Rust loader; ``model_names``, ``generate_models`` and
``generate_json_codecs`` expose the Rust code generator.

The pure-LML runtime surfaces as ``load`` and ``compile``: both return a
compiled model registry of generated Python classes with ``from_json``,
``from_yaml``, ``from_toml``, ``from_xml`` and matching ``to_*`` methods that
delegate to the Rust executable codecs.

The surface is additive. Plan-engine entry points (hydration and emission over
the compiled plan wire) are added alongside these names rather than replacing
them.
"""
from ._lutaml_native import (
    Graph,
    GraphError,
    LmlCastError,
    LmlIoError,
    LmlParseError,
    LmlValidationError,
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
from ._lml import (
    LmlAttributeMetadata,
    LmlClassMetadata,
    LmlCompiledModel,
    LmlEnumMetadata,
    LmlMappingMetadata,
    LmlMetadata,
    LmlModel,
    LmlNamespaceMetadata,
    compile,
    load,
)

# Convenience aliases matching the Ruby LML entry points.
LmlError = LutamlError
CompiledModel = LmlCompiledModel
LoadedModel = LmlCompiledModel

__all__ = [
    "Graph",
    "GraphError",
    "CompiledModel",
    "LoadedModel",
    "LmlAttributeMetadata",
    "LmlCastError",
    "LmlClassMetadata",
    "LmlCompiledModel",
    "LmlEnumMetadata",
    "LmlError",
    "LmlIoError",
    "LmlMappingMetadata",
    "LmlMetadata",
    "LmlModel",
    "LmlNamespaceMetadata",
    "LmlParseError",
    "LmlValidationError",
    "LutamlError",
    "NodeView",
    "PortableBundle",
    "Record",
    "__version__",
    "capabilities",
    "from_neutral",
    "compile",
    "generate_json_codecs",
    "generate_models",
    "load",
    "model_names",
    "to_neutral",
    "validate_bundle",
    "validate_portable",
    "write_portable",
]
