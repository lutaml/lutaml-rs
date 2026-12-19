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
from typing import Optional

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
    registry_detect_json,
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


def canonical_form(format: str, text: str) -> str:
    """Canonical form for XML (C14N 1.1), JSON (RFC 8785 JCS), or YAML."""
    from ._lutaml_native import canonical_form as _canonical_form

    return _canonical_form(format, text)


def canonical_digest(format: str, text: str) -> str:
    """Lowercase SHA-256 digest of the canonical form."""
    from ._lutaml_native import canonical_digest as _canonical_digest

    return _canonical_digest(format, text)


def canonical_equivalent(
    format: str, first: str, second: str, profile: Optional[str] = None
) -> bool:
    """Canonical equivalence under the default or a named canon profile."""
    from ._lutaml_native import canonical_equivalent as _canonical_equivalent

    return _canonical_equivalent(format, first, second, profile)


def canonical_diff(
    format: str, first: str, second: str, profile: Optional[str] = None
) -> str:
    """Structured canon diff as a JSON object."""
    from ._lutaml_native import canonical_diff as _canonical_diff

    return _canonical_diff(format, first, second, profile)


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
    "canonical_diff",
    "canonical_digest",
    "canonical_equivalent",
    "canonical_form",
    "capabilities",
    "from_neutral",
    "compile",
    "generate_json_codecs",
    "generate_models",
    "load",
    "model_names",
    "registry_detect_json",
    "to_neutral",
    "validate_bundle",
    "validate_portable",
    "write_portable",
]
