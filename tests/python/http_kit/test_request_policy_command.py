import support
import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

sys.path.insert(0, str(support.ROOT / 'conformance/tools'))
import request_policy_check


class RequestPolicyCommand(unittest.TestCase):
    def test_every_backend_prepares_its_log_directory(self):
        for backend in ('interpreter', 'vm'):
            with self.subTest(backend=backend), tempfile.TemporaryDirectory() as directory:
                root = Path(directory)
                with patch.object(request_policy_check, 'ROOT', root):
                    command = request_policy_check.command(backend)
                self.assertTrue(command)
                self.assertTrue((root / 'build/request-policy').is_dir())
