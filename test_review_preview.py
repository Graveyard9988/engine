from copy import deepcopy
import unittest

from review_preview import validate


HOST = "4" * 40
VERSION = "1.0.0-beta.1"
DIGESTS = ["1" * 64, "2" * 64]
DRAFT = {
    "draft": True, "prerelease": True, "tag_name": "engines-" + HOST,
    "assets": [
        {"id": i, "name": f"{engine}-{VERSION}-arm64-v8a.egengine",
         "state": "uploaded", "size": 10, "digest": "sha256:" + DIGESTS[i]}
        for i, engine in enumerate(["inugram", "extera"])
    ],
}


class PreviewTests(unittest.TestCase):
    def test_accepts_reviewed_draft(self):
        self.assertEqual(len(validate(DRAFT, HOST, VERSION, DIGESTS)), 2)

    def test_updates_require_a_separate_versioned_draft_and_cannot_publish_it(self):
        draft = {**DRAFT, "tag_name": f"engines-{HOST}-{VERSION}"}
        self.assertEqual(len(validate(draft, HOST, VERSION, DIGESTS, update=True)), 2)
        with self.assertRaises(ValueError):
            validate(DRAFT, HOST, VERSION, DIGESTS, update=True)
        with self.assertRaises(ValueError):
            validate(draft, HOST, VERSION, DIGESTS)
        with self.assertRaises(ValueError):
            validate(draft, HOST, VERSION, DIGESTS, signed=True, update=True)

    def test_rejects_unapproved_version_or_digest(self):
        for host, version, digests in [(HOST, "1.0.0", DIGESTS), ("main", VERSION, DIGESTS),
                                       (HOST, VERSION, DIGESTS[::-1]), (HOST, VERSION, ["1", "2"])]:
            with self.subTest(host=host, version=version, digests=digests), self.assertRaises(ValueError):
                validate(DRAFT, host, version, digests)

    def test_rejects_stable_published_or_wrong_draft(self):
        for fields in [{"draft": False}, {"prerelease": False}, {"tag_name": "other"}]:
            with self.subTest(fields=fields), self.assertRaises(ValueError):
                validate({**DRAFT, **fields}, HOST, VERSION, DIGESTS)

    def test_rejects_extra_or_missing_assets(self):
        for assets in [DRAFT["assets"][:1], DRAFT["assets"] * 2,
                       DRAFT["assets"] + [{"name": "file.apk"}]]:
            with self.subTest(assets=assets), self.assertRaises(ValueError):
                validate({**DRAFT, "assets": assets}, HOST, VERSION, DIGESTS)

    def test_rejects_incomplete_assets(self):
        for change in [{"state": "starter"}, {"size": 0}, {"size": 129 * 1024 ** 2}, {"digest": None}]:
            draft = deepcopy(DRAFT)
            draft["assets"][0].update(change)
            with self.subTest(change=change), self.assertRaises(ValueError):
                validate(draft, HOST, VERSION, DIGESTS)


if __name__ == "__main__":
    unittest.main()
