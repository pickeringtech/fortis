"""Platform 10.1 (X-943, D-1058): a `.env` is world-readable only when every user of the host can read it: the file
has the world-read bit and every directory from the file system's root down to it the world-search bit. A test's file
system is a root only its owner can enter, so a `.env` a test writes there is not. fortis-runtime's
`config::world_readable` has the same rule and the same cases."""
import os
import tempfile
import unittest

import support  # noqa: F401  (puts the repository on the path)

from interpreter import config


@unittest.skipUnless(os.name == "posix", "the rule reads POSIX modes")
class WorldReadable(unittest.TestCase):
    def layout(self, mode: int, file: int):
        base = tempfile.mkdtemp()
        self.addCleanup(lambda: __import__("shutil").rmtree(base, ignore_errors=True))
        os.chmod(base, 0o755)
        root = os.path.join(base, "root")
        os.mkdir(root)
        os.chmod(root, mode)
        env = os.path.join(root, ".env")
        with open(env, "w", encoding="utf-8", newline="") as f:
            f.write("APP__TOKEN=t\n")
        os.chmod(env, file)
        return root, env

    def test_x943_a_dotenv_every_user_can_reach_and_read_is_world_readable(self):
        root, env = self.layout(0o755, 0o644)
        self.assertTrue(config.world_readable(env, root))

    def test_x943_a_private_file_is_not(self):
        root, env = self.layout(0o755, 0o600)
        self.assertFalse(config.world_readable(env, root))

    def test_x943_a_dotenv_in_a_root_only_its_owner_can_enter_is_not(self):
        root, env = self.layout(0o700, 0o644)
        self.assertFalse(config.world_readable(env, root))

    def test_x943_a_missing_file_is_not(self):
        root, _ = self.layout(0o755, 0o644)
        self.assertFalse(config.world_readable(os.path.join(root, "absent"), root))


if __name__ == "__main__":
    unittest.main()
