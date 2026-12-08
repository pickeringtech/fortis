"""v0.3 R8 (Platform 10.1, X-905): the configuration loader's layers, key spellings, secret rules and failures, over
the table fortis-runtime's `config.rs` shares (tests/cases/config/loader.json)."""
import unittest
from support import forall, table_tests
from interpreter import config


def check(test, data, expect):
    test.assertEqual(config.load(data["schema"], data["inputs"]), expect)


class Loader(unittest.TestCase):
    @forall(lambda rng: "".join(rng.choice("abcXYZ019_") for _ in range(rng.randrange(1, 12))))
    def test_snake_is_idempotent_and_lower(self, name):
        once = config.snake(name)
        self.assertEqual(once, once.lower())
        self.assertEqual(config.snake(once), once)

    @forall(lambda rng: str(rng.randrange(-10**30, 10**30)))
    def test_no_failure_carries_the_value(self, text):
        schema = {"fields": [{"name": "port", "type": "int", "optional": False, "default": True, "lo": 1, "hi": 65535}]}
        got = config.load(schema, {"environment": {"APP__PORT": text + "x"}, "files": {}, "dotenv_world_readable": False, "args": []})
        self.assertNotIn(text, str(got["failure"]))


class Initialised(unittest.TestCase):
    """X-953, D-1142: the text an initialiser gave a string field no layer set is judged after the load, as
    fortis-runtime's `initialised_text` and `set_at` judge it for the VM and native code."""

    class Obj:
        def __init__(self, **fields):
            self.fields = fields

    URL = {"name": "url", "type": "string", "optional": False, "default": True, "lo": None, "hi": None}

    def failure(self, schema, tree, value):
        try:
            config.initialised(schema, tree, value, [])
        except config.Fail as e:
            return e.failure
        return None

    def test_userinfo_from_an_initialiser_fails(self):
        got = self.failure([self.URL], {}, self.Obj(url="postgres://u:p@h/db"))
        self.assertEqual(got, {"code": "config.credential", "key": "url", "source": "initialiser",
                               "reason": "carries a credential but is not a Secret"})

    def test_a_layer_s_text_is_not_judged_again(self):
        self.assertIsNone(self.failure([self.URL], {"url": "postgres://h/db"}, self.Obj(url="postgres://h/db")))

    def test_a_section_s_initialiser_is_judged_by_its_path(self):
        schema = [{"name": "db", "type": "section", "optional": False, "default": True, "lo": None, "hi": None, "fields": [self.URL]}]
        got = self.failure(schema, {}, self.Obj(db=self.Obj(url="postgres://u:p@h/db")))
        self.assertEqual(got["key"], "db.url")

    def test_text_without_userinfo_loads(self):
        self.assertIsNone(self.failure([self.URL], {}, self.Obj(url="postgres://h/db")))
        self.assertIsNone(self.failure([dict(self.URL, optional=True)], {}, self.Obj(url=None)))


table_tests(Loader, "config/loader.json", check)
