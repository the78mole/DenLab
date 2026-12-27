from strictdoc.core.project_config import ProjectConfig


def create_config() -> ProjectConfig:
    return ProjectConfig(
        project_title="DenLab",
        dir_for_sdoc_cache="output/_cache",
        project_features=[
            "TABLE_SCREEN",
            "TRACEABILITY_SCREEN",
            "DEEP_TRACEABILITY_SCREEN",
            "TRACEABILITY_MATRIX_SCREEN",
            "SEARCH",
            "PROJECT_STATISTICS_SCREEN",
            "CHOICE_STATISTICS_SCREEN",
            "TREE_MAP_SCREEN",
            "DIFF",
            # Links requirements to the source code. The code references the
            # requirements with @relation(UID, scope=...), see
            # CONTRIBUTING.md.
            "REQUIREMENT_TO_SOURCE_TRACEABILITY",
            # ALL_FEATURES does not enable STATIC_EDITING.
            "STATIC_EDITING",
        ],
        grammars={
            "@denlab": "req/sdoc/grammar.sgra",
        },
        # Not "/req/sdoc/": StrictDoc would then not find the pictures in
        # "req/sdoc/_assets", because it stops its search at "req/".
        include_doc_paths=[
            "/req/",
        ],
        exclude_doc_paths=[
            "/req/*.md",
        ],
        # StrictDoc only scans these files for @relation markers.
        include_source_paths=[
            "/.github/workflows/**.yml",
            "/core/src/**.rs",
            "/core/tests/**.rs",
            "/web/src/**.ts",
            "/web/src/**.tsx",
            "/web/tests/**.ts",
            "/web/tests/**.tsx",
            "/tests/**.py",
            "/tools/**.py",
            "/drivers/python/**.py",
        ],
    )
