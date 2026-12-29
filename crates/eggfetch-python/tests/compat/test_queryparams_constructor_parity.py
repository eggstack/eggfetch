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

class TestQueryParamsMutationNormalization:
    def test_update_accepts_list_of_pairs_and_replaces_existing(self):
        params = QueryParams([("a", "1"), ("x", "keep")])
        params.update([("a", "2"), ("a", "3")])
        assert params.multi_items() == [("x", "keep"), ("a", "2"), ("a", "3")]
        assert params["a"] == "3"

    def test_update_accepts_mapping_with_list_values(self):
        params = QueryParams({"a": "1"})
        params.update({"a": ["2", "3"], "b": None, "c": True})
        assert params.multi_items() == [
            ("a", "2"),
            ("a", "3"),
            ("b", ""),
            ("c", "true"),
        ]

    def test_update_accepts_query_string_and_bytes(self):
        params = QueryParams()
        params.update("a=1&a=2")
        params.update(b"b=3&empty=")
        assert params.multi_items() == [
            ("a", "1"),
            ("a", "2"),
            ("b", "3"),
            ("empty", ""),
        ]

    def test_merge_accepts_list_mapping_and_duplicates(self):
        params = QueryParams([("a", "1")])
        params.merge([("b", "1"), ("b", "2")])
        params.merge({"c": ["3", "4"]})
        assert params.multi_items() == [
            ("a", "1"),
            ("b", "1"),
            ("b", "2"),
            ("c", "3"),
            ("c", "4"),
        ]

    def test_merge_accepts_query_string_and_bytes(self):
        params = QueryParams("a=1")
        params.merge("b=2&b=3")
        params.merge(b"c=4")
        assert params.multi_items() == [
            ("a", "1"),
            ("b", "2"),
            ("b", "3"),
            ("c", "4"),
        ]

    def test_update_and_merge_none_are_noops(self):
        params = QueryParams({"a": "1"})
        params.update(None)
        params.merge(None)
        assert params.multi_items() == [("a", "1")]
