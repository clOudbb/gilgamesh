"""Test the advisory release report without contacting upstream."""

import unittest
from unittest.mock import Mock, patch

import check_engines
from engines import gallery_dl


class ReportTests(unittest.TestCase):
    def setUp(self):
        self.enterContext(patch.object(check_engines.engines, "BUNDLED", (gallery_dl,)))
        self.enterContext(patch.object(gallery_dl, "version", return_value="1.2.8"))
        published = {"upload_time_iso_8601": "2026-12-04T17:39:13Z", "yanked": False}
        self.index = {"releases": {
            "1.2.10": [published], "1.2.9": [published], "1.2.8": [published],
            "1.3.0rc1": [published], "2.0.0.dev2": [published], "2.0.0": [],
            "1.3.0": [dict(published, yanked=True)],
        }}

    def test_latest_is_numeric_stable_not_yanked_and_includes_intervening_notes(self):
        github = [{"tag_name": "v1.2.9", "body": "### Extractors\n- **twitter**\n"
                   "  - change default to `timeline` ([#123](https://bad.test))\n::error::untrusted"},
                  {"tag_name": "v1.2.10", "body": "### Pawchive"}]
        report = check_engines.report(Mock(side_effect=[self.index, github]))
        self.assertIn("| gallery-dl | 1.2.8 | 1.2.10 | 2026-12-04 | Update available", report)
        self.assertIn("releases/tag/v1.2.9", report)
        self.assertIn("releases/tag/v1.2.10", report)
        self.assertIn("Twitter", report)
        self.assertIn("change default to timeline", report)
        self.assertIn("saved profile sources", report)
        self.assertNotIn("bad.test", report)
        self.assertIn("Pawchive", report)
        self.assertNotIn("untrusted", report)
        self.assertNotIn("1.3.0", report)

    def test_notes_failure_still_reports_version(self):
        report = check_engines.report(Mock(side_effect=[self.index, TimeoutError()]))
        self.assertIn("1.2.10", report)
        self.assertIn("Notes unavailable", report)

    def test_one_unavailable_source_does_not_mask_the_rest(self):
        other = Mock(NAME="other", version=lambda: "4.0.1")
        other.check_updates.return_value = ("4.0.1", "2026-11-01", "Current", [])
        with patch.object(check_engines.engines, "BUNDLED", (gallery_dl, other)):
            for problem in (TimeoutError(), {}, {"releases": {}}, {"releases": {"1.0.0": [None]}}):
                report = check_engines.report(Mock(side_effect=[problem]))
                self.assertIn("Check failed", report)
                self.assertIn("| other | 4.0.1 | 4.0.1", report)

    def test_no_update_never_recommends_a_downgrade(self):
        for current, status in [("1.2.10", "Current"), ("1.2.11", "Ahead")]:
            with patch.object(gallery_dl, "version", return_value=current):
                fetch = Mock(return_value=self.index)
                self.assertIn(status, check_engines.report(fetch))
                fetch.assert_called_once()


if __name__ == "__main__":
    unittest.main()
