"""HTTPX-compatible QueryParams constructor coercion."""

from __future__ import annotations

import pytest

from eggfetch.compat.httpx import QueryParams


class TestQueryParamsConstructorNormalization:
    def test_mapping_expands_list_and_tuple_values(self):
        params = QueryParams(
            {
                "a": [1, 2],
                "b": ("x", "y"),
                "c": None,
                "d": True,
                "e": False,
            }
        )
        assert params.multi_items() == [
            ("a", "1"),
            ("a", "2"),
            ("b", "x"),
            ("b", "y"),
            ("c", ""),
            ("d", "true"),
            ("e", "false"),
        ]

    def test_mapping_scalar_values_are_stringified(self):
        assert QueryParams({"a": None}).multi_items() == [("a", "")]
        assert QueryParams({"a": True}).multi_items() == [("a", "true")]
        assert QueryParams({"a": False}).multi_items() == [("a", "false")]
        assert QueryParams({"a": 3}).multi_items() == [("a", "3")]

    def test_list_of_pairs_keeps_one_value_per_pair(self):
        params = QueryParams(
            [
                ("a", None),
                ("b", True),
                ("c", False),
                ("a", 2),
                ("d", [1, 2]),
            ]
        )
        assert params.multi_items() == [
            ("a", ""),
            ("b", "true"),
            ("c", "false"),
            ("a", "2"),
            ("d", "[1, 2]"),
        ]

    def test_kwargs_expand_list_and_convert_values(self):
        params = QueryParams(a=[1, 2], b=None, c=True, d=False)
        assert params.multi_items() == [
            ("a", "1"),
            ("a", "2"),
            ("b", ""),
            ("c", "true"),
            ("d", "false"),
        ]

    def test_bytes_parse_ascii_query(self):
        params = QueryParams(b"a=1&a=2&b=")
        assert params.multi_items() == [("a", "1"), ("a", "2"), ("b", "")]

    def test_existing_forms_preserved(self):
        assert QueryParams(None).multi_items() == []
        assert QueryParams("a=1&b=2").multi_items() == [("a", "1"), ("b", "2")]
        assert QueryParams(QueryParams([("a", "1")])).multi_items() == [("a", "1")]
        with pytest.raises(TypeError):
            QueryParams(123)
