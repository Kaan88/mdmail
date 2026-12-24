import unittest
from pathlib import Path
from unittest.mock import patch

import upstream_watch as watch


class IssueBody(unittest.TestCase):
    def test_marker_stays_outside_truncated_fences(self):
        marker = watch.release_marker("example", "v1")
        for block in [watch.fenced("a\n```\nb\n" + "x" * 200), "~~~text\n" + "x" * 200 + "\n~~~"]:
            with self.subTest(delimiter=block[0]):
                body = "Heading\n\n" + block + "\n\n" + marker
                submitted = []

                def capture(argv, **kwargs):
                    submitted.append(Path(argv[argv.index("--body-file") + 1]).read_text())

                with patch.object(watch, "BODY_LIMIT", 60), patch.object(watch.subprocess, "run", capture):
                    watch.post("Report", body)
                text, = submitted
                self.assertTrue(text.startswith("Heading"))
                self.assertTrue(text.rstrip().endswith(marker))
                self.assertEqual(text.count(marker), 1)
                fence = block.splitlines()[0].removesuffix("markdown").removesuffix("text")
                self.assertEqual(text.count(fence) % 2, 0)


if __name__ == "__main__":
    unittest.main()
