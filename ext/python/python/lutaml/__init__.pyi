from typing import Optional

from ._lutaml_native import (
    LutamlError as LutamlError,
    PortableBundle as PortableBundle,
    Record as Record,
    __version__ as __version__,
    capabilities as capabilities,
    generate_json_codecs as generate_json_codecs,
    generate_models as generate_models,
    model_names as model_names,
    validate_bundle as validate_bundle,
    validate_portable as validate_portable,
    write_portable as write_portable,
)

def canonical_form(format: str, text: str) -> str: ...
def canonical_digest(format: str, text: str) -> str: ...
def canonical_equivalent(
    format: str, first: str, second: str, profile: Optional[str] = None
) -> bool: ...
def canonical_diff(
    format: str, first: str, second: str, profile: Optional[str] = None
) -> str: ...

__all__: list[str]
