"""Pure-LML runtime: compile LML declarations into dynamic Python classes.

Generated classes mirror the LML model graph (attributes, defaults,
collections, enums, namespaces and mappings) and delegate all parsing,
validation and emission to the Rust executable ``ModelCodec`` plans.
"""
from __future__ import annotations

import copy
import datetime as _datetime
import decimal as _decimal
import json as _json
import os as _os
from collections.abc import Mapping
from typing import Any, Dict, List, Optional, Tuple

from . import _lutaml_native as _native

__all__ = [
    "LmlAttributeMetadata",
    "LmlClassMetadata",
    "LmlCompiledModel",
    "LmlEnumMetadata",
    "LmlMappingMetadata",
    "LmlMetadata",
    "LmlModel",
    "LmlNamespaceMetadata",
    "compile",
    "load",
]


class LmlMetadata(Mapping):
    """Read-only metadata record supporting attribute and key access."""

    def __init__(self, data: Mapping[str, Any]):
        object.__setattr__(self, "_data", dict(data))

    def __getattribute__(self, name: str) -> Any:
        # Metadata keys shadow mapping methods (for example an attribute's
        # ``values`` enum list stays reachable by attribute access).
        if name.startswith("_"):
            return object.__getattribute__(self, name)
        data = object.__getattribute__(self, "_data")
        if name in data:
            return data[name]
        return object.__getattribute__(self, name)

    def __getitem__(self, key: str) -> Any:
        return self._data[key]

    def __getattr__(self, name: str) -> Any:
        try:
            return self._data[name]
        except KeyError:
            raise AttributeError(name) from None

    def __iter__(self):
        return iter(self._data)

    def __len__(self) -> int:
        return len(self._data)

    def __contains__(self, key: object) -> bool:
        return key in self._data

    def get(self, key: str, default: Any = None) -> Any:
        return self._data.get(key, default)

    def keys(self):
        return self._data.keys()

    def values(self):
        return self._data.values()

    def items(self):
        return self._data.items()

    def to_dict(self) -> Dict[str, Any]:
        return _plain_metadata(self._data)

    def __repr__(self) -> str:
        return f"{type(self).__name__}({self._data!r})"


class LmlAttributeMetadata(LmlMetadata):
    """Metadata for one compiled model attribute."""


class LmlClassMetadata(LmlMetadata):
    """Metadata for one compiled model class or data type."""


class LmlEnumMetadata(LmlMetadata):
    """Metadata for one compiled LML enum."""


class LmlNamespaceMetadata(LmlMetadata):
    """Metadata for one declared LML namespace."""


class LmlMappingMetadata(LmlMetadata):
    """Metadata for one compiled serialization mapping."""


def _plain_metadata(value: Any) -> Any:
    if isinstance(value, LmlMetadata):
        return {key: _plain_metadata(item) for key, item in value.items()}
    if isinstance(value, Mapping):
        return {key: _plain_metadata(item) for key, item in value.items()}
    if isinstance(value, (list, tuple)):
        return [_plain_metadata(item) for item in value]
    return value


def _type_metadata(data: Mapping[str, Any]) -> LmlMetadata:
    wrapped = dict(data)
    if isinstance(wrapped.get("element"), Mapping):
        wrapped["element"] = _type_metadata(wrapped["element"])
    if wrapped.get("values") is not None:
        wrapped["values"] = list(wrapped["values"])
    return LmlMetadata(wrapped)


def _wrap_rule(data: Mapping[str, Any]) -> LmlMetadata:
    return LmlMetadata(dict(data))


def _wrap_mapping_entry(data: Mapping[str, Any]) -> LmlMappingMetadata:
    wrapped = dict(data)
    rules = wrapped.get("rules")
    if isinstance(rules, list):
        wrapped["rules"] = [
            _wrap_rule(rule) if isinstance(rule, Mapping) else rule
            for rule in rules
        ]
    return LmlMappingMetadata(wrapped)


def _attribute_metadata(
    name: str, data: Mapping[str, Any], registry: Optional["LmlCompiledModel"] = None
) -> LmlAttributeMetadata:
    wrapped = dict(data)
    wrapped["name"] = wrapped.get("name") or name
    resolved = wrapped.get("resolved_type")
    if isinstance(resolved, Mapping):
        wrapped["resolved_type"] = _type_metadata(resolved)
    cardinality = wrapped.get("cardinality")
    if isinstance(cardinality, Mapping):
        wrapped["cardinality"] = LmlMetadata(dict(cardinality))
    wire = wrapped.get("wire")
    if isinstance(wire, Mapping):
        wrapped["wire"] = LmlMetadata(dict(wire))
    wrapped["values"] = list(wrapped.get("values") or [])
    wrapped.setdefault("base_kind", "unknown")
    wrapped.setdefault("base_name", "")
    wrapped.setdefault("collection", False)
    wrapped.setdefault("required", False)
    wrapped.setdefault("has_default", False)
    wrapped.setdefault("render_nil", False)
    return LmlAttributeMetadata(wrapped)


def _enum_metadata(
    name: str, data: Mapping[str, Any], registry: Optional["LmlCompiledModel"] = None
) -> LmlEnumMetadata:
    wrapped = dict(data)
    wrapped["name"] = wrapped.get("name") or name
    wrapped["values"] = list(wrapped.get("values") or [])
    members_raw = wrapped.get("members") or {}
    members: Dict[str, LmlAttributeMetadata] = {}
    if isinstance(members_raw, Mapping):
        for member_name, member_data in members_raw.items():
            if isinstance(member_data, Mapping):
                members[member_name] = _attribute_metadata(
                    member_name, member_data, registry
                )
    wrapped["members"] = members
    wrapped["member_names"] = list(
        wrapped.get("member_names") or list(members.keys())
    )
    member_fields = wrapped.get("member_fields")
    if isinstance(member_fields, list):
        wrapped["member_fields"] = [
            LmlMetadata(dict(field))
            if isinstance(field, Mapping)
            else field
            for field in member_fields
        ]
    return LmlEnumMetadata(wrapped)


def _class_metadata(
    name: str, data: Mapping[str, Any], registry: "LmlCompiledModel"
) -> LmlClassMetadata:
    wrapped = dict(data)
    wrapped["name"] = name
    attributes_raw = data.get("attributes") or {}
    order = list(data.get("attribute_names") or list(attributes_raw.keys()))
    attributes: Dict[str, LmlAttributeMetadata] = {}
    for attribute_name in order:
        if attribute_name in attributes_raw:
            attributes[attribute_name] = _attribute_metadata(
                attribute_name, attributes_raw[attribute_name], registry
            )
    for attribute_name, attribute_data in attributes_raw.items():
        if attribute_name not in attributes:
            order.append(attribute_name)
            attributes[attribute_name] = _attribute_metadata(
                attribute_name, attribute_data, registry
            )
    wrapped["attributes"] = attributes
    wrapped["attribute_names"] = order
    wrapped["attribute_order"] = tuple(order)
    namespace = data.get("namespace")
    namespace_meta = (
        LmlNamespaceMetadata(dict(namespace))
        if isinstance(namespace, Mapping)
        else None
    )
    namespace_ref = data.get("namespace_ref")
    if namespace_meta is None and isinstance(namespace_ref, str) and registry is not None:
        namespace_meta = registry.namespaces.get(namespace_ref)
    wrapped["namespace"] = namespace_meta
    mappings_raw = data.get("mappings") or {}
    mappings: Dict[str, List[LmlMappingMetadata]] = {}
    if isinstance(mappings_raw, Mapping):
        for format_name, entries in mappings_raw.items():
            if isinstance(entries, list):
                mappings[format_name] = [
                    _wrap_mapping_entry(entry)
                    if isinstance(entry, Mapping)
                    else entry
                    for entry in entries
                ]
    wrapped["mappings"] = mappings
    for key in ("xml_mappings", "key_value_mappings"):
        entries = data.get(key)
        wrapped[key] = (
            [
                _wrap_mapping_entry(entry)
                if isinstance(entry, Mapping)
                else entry
                for entry in entries
            ]
            if isinstance(entries, list)
            else []
        )
    enum_refs: Dict[str, LmlEnumMetadata] = {}
    for attribute in attributes.values():
        if attribute.base_kind == "enum" and registry is not None:
            enum_meta = registry.enums.get(attribute.base_name)
            if enum_meta is not None:
                enum_refs[attribute.base_name] = enum_meta
    wrapped["enums"] = enum_refs
    defaults: Dict[str, Any] = {}
    for attribute_name, attribute in attributes.items():
        if attribute.has_default:
            defaults[attribute_name] = _default_value(attribute)
    wrapped["defaults"] = defaults
    wrapped.setdefault("kind", "class")
    wrapped.setdefault("comments", [])
    wrapped.setdefault("parent", None)
    wrapped.setdefault("abstract", False)
    wrapped.setdefault("definition", None)
    wrapped.setdefault("element_name", None)
    wrapped.setdefault("namespace_ref", None)
    return LmlClassMetadata(wrapped)


# ---------------------------------------------------------------------------
# Value coercion and conversion
# ---------------------------------------------------------------------------


def _convert_scalar_default(meta: LmlAttributeMetadata, value: Any) -> Any:
    if value is None or isinstance(value, (dict, list)):
        return value
    kind = meta.base_kind
    name = meta.base_name
    if kind != "builtin":
        return value
    if name in ("integer", "positive_integer", "non_negative_integer"):
        if isinstance(value, bool):
            return int(value)
        try:
            return int(value)
        except (TypeError, ValueError):
            return value
    if name in ("float", "decimal", "rational"):
        try:
            return float(value)
        except (TypeError, ValueError):
            return value
    if name == "boolean":
        if isinstance(value, str):
            return value.strip().lower() in ("true", "1")
        return bool(value)
    if isinstance(value, str):
        return value
    return str(value)


def _convert_default(meta: LmlAttributeMetadata, value: Any) -> Any:
    if value is None:
        return None
    if meta.collection:
        items = value if isinstance(value, list) else [value]
        return [_convert_scalar_default(meta, item) for item in items]
    return _convert_scalar_default(meta, value)


def _default_value(meta: LmlAttributeMetadata) -> Any:
    if meta.has_default:
        return _convert_default(meta, copy.deepcopy(meta.get("default")))
    if meta.collection:
        return []
    return None


def _coerce_item(
    registry: Optional["LmlCompiledModel"], meta: LmlAttributeMetadata, item: Any
) -> Any:
    if item is None:
        return None
    if isinstance(item, _native.LmlInstance):
        target = (
            registry.classes.get(item.class_name)
            if registry is not None
            else None
        )
        if target is not None:
            return target._from_native(item)
        return item.fields()
    if meta.base_kind == "model" and registry is not None:
        target = registry.classes.get(meta.base_name)
        if target is not None:
            if isinstance(item, target):
                return item
            if isinstance(item, LmlModel):
                raise TypeError(
                    f"expected {target.__name__} for attribute "
                    f"{meta.name!r}, got {type(item).__name__}"
                )
            if isinstance(item, Mapping):
                return target(**dict(item))
    return item


def _coerce_value(
    registry: Optional["LmlCompiledModel"],
    meta: LmlAttributeMetadata,
    value: Any,
) -> Any:
    if value is None:
        return None
    if meta.collection:
        if isinstance(value, (list, tuple)):
            return [_coerce_item(registry, meta, item) for item in value]
        return value
    return _coerce_item(registry, meta, value)


def _to_native_value(value: Any) -> Any:
    if isinstance(value, LmlModel):
        return value._fields_for_codec()
    if isinstance(value, Mapping):
        return {str(key): _to_native_value(item) for key, item in value.items()}
    if isinstance(value, (list, tuple)):
        return [_to_native_value(item) for item in value]
    if isinstance(value, (_datetime.datetime, _datetime.date, _datetime.time)):
        return value.isoformat()
    if isinstance(value, _decimal.Decimal):
        return str(value)
    return value


def _to_native_field(meta: LmlAttributeMetadata, value: Any) -> Any:
    """Convert one Python attribute value to its native lexical shape."""
    if value is None:
        return None
    if isinstance(value, LmlModel):
        return value._fields_for_codec()
    if isinstance(value, (list, tuple)):
        return [_to_native_field(meta, item) for item in value]
    if isinstance(value, Mapping):
        return _to_native_value(value)
    if isinstance(value, (_datetime.datetime, _datetime.date, _datetime.time)):
        return value.isoformat()
    if isinstance(value, _decimal.Decimal):
        return str(value)
    if meta.base_kind != "builtin":
        return value
    name = meta.base_name
    if name in ("integer", "positive_integer", "non_negative_integer"):
        if isinstance(value, bool):
            return value
        if isinstance(value, int):
            return value
        if isinstance(value, str):
            try:
                return int(value)
            except ValueError:
                return value
        if isinstance(value, float) and value.is_integer():
            return int(value)
        return value
    if name in ("float", "decimal", "rational"):
        if isinstance(value, bool):
            return value
        if isinstance(value, (int, float)):
            return float(value) if name == "float" else str(value)
        if isinstance(value, str):
            if name == "float":
                try:
                    return float(value)
                except ValueError:
                    return value
            return value
        return value
    if name == "boolean":
        if isinstance(value, bool):
            return value
        if isinstance(value, str):
            lowered = value.strip().lower()
            if lowered in ("true", "t", "yes", "y", "1"):
                return True
            if lowered in ("false", "f", "no", "n", "0"):
                return False
        return value
    return value


def _to_plain_value(value: Any) -> Any:
    if isinstance(value, LmlModel):
        return value.to_dict()
    if isinstance(value, Mapping):
        return {key: _to_plain_value(item) for key, item in value.items()}
    if isinstance(value, (list, tuple)):
        return [_to_plain_value(item) for item in value]
    return value


def _wrap_native_value(
    registry: Optional["LmlCompiledModel"], value: Any
) -> Any:
    if isinstance(value, _native.LmlInstance):
        target = (
            registry.classes.get(value.class_name)
            if registry is not None
            else None
        )
        if target is not None:
            return target._from_native(value)
        return _wrap_native_value(registry, value.fields())
    if isinstance(value, (list, tuple)):
        return [_wrap_native_value(registry, item) for item in value]
    if isinstance(value, Mapping):
        return {
            key: _wrap_native_value(registry, item)
            for key, item in value.items()
        }
    return value


# ---------------------------------------------------------------------------
# Generated model base class
# ---------------------------------------------------------------------------


class LmlModel:
    """Base class for LML classes generated by :func:`lutaml.load`."""

    __lml_name__: str
    __lml_metadata__: LmlClassMetadata
    __lml_attributes__: Dict[str, LmlAttributeMetadata]
    __lml_attribute_order__: Tuple[str, ...]
    __lml_codec__: Any
    __lml_registry__: "LmlCompiledModel"

    def __init__(self, *args: Any, **kwargs: Any) -> None:
        cls = type(self)
        order = cls.__lml_attribute_order__
        attributes = cls.__lml_attributes__
        if len(args) > len(order):
            raise TypeError(
                f"{cls.__name__}() takes at most {len(order)} positional "
                f"arguments ({len(args)} given)"
            )
        provided: Dict[str, Any] = {}
        for name, value in zip(order, args):
            provided[name] = value
        for name, value in kwargs.items():
            if name not in attributes:
                raise TypeError(
                    f"{cls.__name__}() got an unexpected keyword argument "
                    f"{name!r}"
                )
            if name in provided:
                raise TypeError(
                    f"{cls.__name__}() got multiple values for argument "
                    f"{name!r}"
                )
            provided[name] = value
        present = set()
        for name in order:
            meta = attributes[name]
            if name in provided:
                value = _coerce_value(cls.__lml_registry__, meta, provided[name])
                present.add(name)
            else:
                value = _default_value(meta)
                if meta.has_default:
                    present.add(name)
            object.__setattr__(self, name, value)
        object.__setattr__(self, "_lml_present", present)

    def __setattr__(self, name: str, value: Any) -> None:
        cls = type(self)
        attributes = getattr(cls, "__lml_attributes__", None)
        if isinstance(attributes, dict) and name in attributes:
            meta = attributes[name]
            value = _coerce_value(cls.__lml_registry__, meta, value)
            object.__setattr__(self, name, value)
            present = object.__getattribute__(self, "_lml_present")
            present.add(name)
        else:
            object.__setattr__(self, name, value)

    @classmethod
    def _from_native(cls, native_instance: Any) -> "LmlModel":
        registry = cls.__lml_registry__
        raw_fields = native_instance.fields()
        attributes = cls.__lml_attributes__
        instance = cls.__new__(cls)
        present = set()
        for name in cls.__lml_attribute_order__:
            meta = attributes[name]
            if name in raw_fields:
                value = _wrap_native_value(registry, raw_fields[name])
                value = _coerce_value(registry, meta, value)
                object.__setattr__(instance, name, value)
                present.add(name)
            else:
                object.__setattr__(
                    instance, name, _default_value(meta)
                )
        object.__setattr__(instance, "_lml_present", present)
        return instance

    def _fields_for_codec(self) -> Dict[str, Any]:
        cls = type(self)
        attributes = cls.__lml_attributes__
        present = object.__getattribute__(self, "_lml_present")
        result: Dict[str, Any] = {}
        for name in cls.__lml_attribute_order__:
            meta = attributes[name]
            value = getattr(self, name)
            if name in present:
                include = True
            elif value is None:
                include = False
            elif (
                meta.collection
                and isinstance(value, (list, tuple))
                and len(value) == 0
            ):
                include = False
            else:
                include = True
            if include:
                result[name] = _to_native_field(meta, value)
        return result

    @classmethod
    def from_json(cls, text: str) -> "LmlModel":
        """Parse a JSON document with the compiled Rust codec."""
        return cls._from_native(cls.__lml_codec__.from_json(text))

    @classmethod
    def from_yaml(cls, text: str) -> "LmlModel":
        """Parse a YAML document with the compiled Rust codec."""
        return cls._from_native(cls.__lml_codec__.from_yaml(text))

    @classmethod
    def from_toml(cls, text: str) -> "LmlModel":
        """Parse a TOML document with the compiled Rust codec."""
        return cls._from_native(cls.__lml_codec__.from_toml(text))

    @classmethod
    def from_xml(cls, text: str) -> "LmlModel":
        """Parse an XML document with the compiled Rust codec."""
        return cls._from_native(cls.__lml_codec__.from_xml(text))

    @classmethod
    def from_format(cls, format: str, text: str) -> "LmlModel":
        """Parse a document in ``json``/``yaml``/``toml``/``xml``."""
        return cls._from_native(cls.__lml_codec__.from_format(format, text))

    @classmethod
    def _native_fields_for(
        cls, mapping: Mapping[str, Any]
    ) -> Dict[str, Any]:
        attributes = cls.__lml_attributes__
        result: Dict[str, Any] = {}
        for name, value in mapping.items():
            meta = attributes.get(name)
            key = str(name)
            if meta is None:
                result[key] = _to_native_value(value)
            else:
                coerced = _coerce_value(cls.__lml_registry__, meta, value)
                result[key] = _to_native_field(meta, coerced)
        return result

    @classmethod
    def from_map(cls, mapping: Mapping[str, Any]) -> "LmlModel":
        """Construct and validate an instance from an attribute mapping."""
        if not isinstance(mapping, Mapping):
            raise TypeError(
                "from_map() expects a mapping of attribute names to values"
            )
        return cls._from_native(
            cls.__lml_codec__.from_map(cls._native_fields_for(mapping))
        )

    @classmethod
    def from_dict(cls, mapping: Mapping[str, Any]) -> "LmlModel":
        """Alias for :meth:`from_map`."""
        return cls.from_map(mapping)

    @classmethod
    def from_hash(cls, mapping: Mapping[str, Any]) -> "LmlModel":
        """Alias for :meth:`from_map`."""
        return cls.from_map(mapping)

    def to_format(self, format: str) -> str:
        """Serialize this instance in ``json``/``yaml``/``toml``/``xml``."""
        return type(self).__lml_codec__.to_format(
            format, self._fields_for_codec()
        )

    def to_json(self) -> str:
        """Serialize this instance with the compiled JSON codec."""
        return self.to_format("json")

    def to_yaml(self) -> str:
        """Serialize this instance with the compiled YAML codec."""
        return self.to_format("yaml")

    def to_toml(self) -> str:
        """Serialize this instance with the compiled TOML codec."""
        return self.to_format("toml")

    def to_xml(self) -> str:
        """Serialize this instance with the compiled XML codec."""
        return self.to_format("xml")

    def validate(self) -> None:
        """Validate this instance against its compiled schema."""
        type(self).__lml_codec__.validate(self._fields_for_codec())

    def to_dict(self) -> Dict[str, Any]:
        """Return the populated attributes as a plain Python dict."""
        cls = type(self)
        attributes = cls.__lml_attributes__
        present = object.__getattribute__(self, "_lml_present")
        result: Dict[str, Any] = {}
        for name in cls.__lml_attribute_order__:
            meta = attributes[name]
            value = getattr(self, name)
            if name in present or not (
                value is None
                or (
                    meta.collection
                    and isinstance(value, (list, tuple))
                    and len(value) == 0
                )
            ):
                result[name] = _to_plain_value(value)
        return result

    def to_map(self) -> Dict[str, Any]:
        """Alias for :meth:`to_dict`."""
        return self.to_dict()

    def to_hash(self) -> Dict[str, Any]:
        """Alias for :meth:`to_dict`."""
        return self.to_dict()

    def __eq__(self, other: object) -> bool:
        if type(self) is not type(other):
            return False
        for name in type(self).__lml_attribute_order__:
            if getattr(self, name) != getattr(other, name):
                return False
        return True

    def __repr__(self) -> str:
        cls = type(self)
        parts = [
            f"{name}={getattr(self, name)!r}"
            for name in cls.__lml_attribute_order__
        ]
        return f"{cls.__name__}({', '.join(parts)})"


def _create_model_class(
    registry: "LmlCompiledModel",
    name: str,
    class_meta: LmlClassMetadata,
    codec: Any,
) -> type:
    definition = class_meta.get("definition")
    doc = f"Generated LML model class {name}."
    if definition:
        doc = f"{doc} {definition}"
    namespace = {
        "__module__": "lutaml",
        "__doc__": doc,
        "__lml_name__": name,
        "__lml_metadata__": class_meta,
        "__lml_attributes__": class_meta.attributes,
        "__lml_attribute_order__": tuple(class_meta.attribute_names),
        "__lml_codec__": codec,
        "__lml_registry__": registry,
        "metadata": class_meta,
        "lml_metadata": class_meta,
        "attributes": class_meta.attributes,
        "attribute_names": tuple(class_meta.attribute_names),
        "namespace": class_meta.namespace,
        "mappings": class_meta.mappings,
        "xml_mappings": class_meta.xml_mappings,
        "key_value_mappings": class_meta.key_value_mappings,
        "enums": class_meta.enums,
        "defaults": class_meta.defaults,
    }
    return type(name, (LmlModel,), namespace)


# ---------------------------------------------------------------------------
# Compiled model registry
# ---------------------------------------------------------------------------


class LmlCompiledModel(Mapping):
    """Mapping of compiled class names to generated Python model classes."""

    def __init__(
        self, native: Any, metadata: Mapping[str, Any]
    ) -> None:
        self._native = native
        self._model_name = metadata.get("name")
        self._versions = dict(metadata.get("versions") or {})
        self.namespaces: Dict[str, LmlNamespaceMetadata] = {
            name: LmlNamespaceMetadata(dict(data))
            for name, data in (metadata.get("namespaces") or {}).items()
        }
        self.enums: Dict[str, LmlEnumMetadata] = {
            name: _enum_metadata(name, data, self)
            for name, data in (metadata.get("enums") or {}).items()
        }
        all_class_metadata: Dict[str, LmlClassMetadata] = {}
        for section in ("classes", "data_types"):
            for name, data in (metadata.get(section) or {}).items():
                all_class_metadata[name] = _class_metadata(name, data, self)
        self.class_metadata = {
            name: meta
            for name, meta in all_class_metadata.items()
            if meta.kind == "class"
        }
        self.data_type_metadata = {
            name: meta
            for name, meta in all_class_metadata.items()
            if meta.kind == "data_type"
        }
        self.metadata = LmlMetadata(
            {
                "name": self._model_name,
                "versions": LmlMetadata(self._versions),
                "namespaces": self.namespaces,
                "enums": self.enums,
                "classes": self.class_metadata,
                "data_types": self.data_type_metadata,
                "primitives": list(metadata.get("primitives") or []),
            }
        )
        self.classes: Dict[str, type] = {}
        for name in native.class_names():
            class_meta = all_class_metadata.get(name)
            if class_meta is None:
                continue
            codec = native.codec(name)
            self.classes[name] = _create_model_class(
                self, name, class_meta, codec
            )
        self.class_names = list(self.classes.keys())
        self.data_types = {
            name: self.classes[name]
            for name in self.data_type_metadata
            if name in self.classes
        }

    @property
    def name(self) -> Optional[str]:
        return self._model_name

    @property
    def versions(self) -> Dict[str, str]:
        return dict(self._versions)

    @property
    def names(self) -> List[str]:
        return list(self.classes.keys())

    def __getitem__(self, key: str) -> type:
        return self.classes[key]

    def __iter__(self):
        return iter(self.classes)

    def __len__(self) -> int:
        return len(self.classes)

    def __contains__(self, key: object) -> bool:
        return key in self.classes

    def __getattr__(self, name: str) -> Any:
        classes = self.__dict__.get("classes")
        if classes is not None and name in classes:
            return classes[name]
        enums = self.__dict__.get("enums")
        if enums is not None and name in enums:
            return enums[name]
        namespaces = self.__dict__.get("namespaces")
        if namespaces is not None and name in namespaces:
            return namespaces[name]
        raise AttributeError(name)

    def get_class(self, name: str) -> type:
        """Return the generated class for ``name`` or raise ``KeyError``."""
        return self.classes[name]

    def codec(self, name: str) -> Any:
        """Return the native executable codec for ``name``."""
        return self._native.codec(name)

    def __repr__(self) -> str:
        return (
            f"LmlCompiledModel(name={self._model_name!r}, "
            f"classes={self.class_names!r})"
        )


def _build_registry(native: Any) -> LmlCompiledModel:
    metadata = _json.loads(native.metadata_json())
    return LmlCompiledModel(native, metadata)


def compile(text: str) -> LmlCompiledModel:
    """Compile inline LML source text into generated Python classes."""
    if not isinstance(text, str):
        raise TypeError("compile() expects LML source text (str)")
    return _build_registry(_native.LmlCompiled.compile(text))


def _load_path(path: Any) -> LmlCompiledModel:
    path_str = _os.fspath(path)
    if isinstance(path_str, bytes):
        path_str = _os.fsdecode(path_str)
    return _build_registry(_native.LmlCompiled.load_path(path_str))


def load(input: Any) -> LmlCompiledModel:
    """Load LML from inline text, a `.lml` file or a directory of sources."""
    if isinstance(input, _os.PathLike):
        return _load_path(input)
    if isinstance(input, str):
        if (
            "\0" not in input
            and "\n" not in input
            and "\r" not in input
            and _os.path.exists(input)
        ):
            return _load_path(input)
        if "{" in input or "\n" in input or "\r" in input:
            return compile(input)
        return _load_path(input)
    raise TypeError(
        "load() expects LML source text, a file path or a directory path"
    )
