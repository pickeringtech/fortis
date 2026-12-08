"""Execute the shared SQL oracle on SQLite, independently of the data runtime.

These tests check the statements' database behaviour, not merely agreement between
checker generators. Parameters cross the specified canonical JSON scalar boundary.
"""
from contextlib import closing
import json
import sqlite3
import unittest

from support import table_tests
from checker.models import analyse

HOSTILE = "O'Brien\"; DROP TABLE \"items\"; -- ${value}\n茶"


def quoted(name):
    return '"' + name.replace('"', '""') + '"'


def sample(column, number, optional_null=False):
    if column.optional and optional_null:
        return None
    if column.enum_variants:
        return column.enum_variants[(number - 1) % len(column.enum_variants)]
    if column.key:
        return "key-" + str(number) if column.base == "String" else number
    return {"Int": number + 2, "Float": number + 0.25,
            "Bool": number % 2 == 1, "String": HOSTILE if number == 1 else "other"}[column.base]


def sql(test, data, expect):
    models, problems = analyse(data["source"])
    test.assertEqual(problems, [])
    model = models[0]
    statements = expect["statements"]
    columns = model.columns
    names = [column.name for column in columns]
    selected = [column for column in columns if column.name in data.get("where", [])]
    inserted = [column for column in columns if not column.generated]
    key = model.key

    with closing(sqlite3.connect(":memory:")) as db:
        db.row_factory = sqlite3.Row

        def run(member, values=()):
            header, separator, statement = statements[member].partition("*/ ")
            test.assertEqual(separator, "*/ ")
            test.assertTrue(header.startswith("/*fortis.data "))
            hints = json.loads(header[len("/*fortis.data "):])
            test.assertEqual(set(hints), {"params", "columns"})
            test.assertEqual(len(hints["params"]), len(values))
            # Each value is separately serialised and bound, never interpolated.
            parameters = [json.loads(json.dumps(value, ensure_ascii=False, allow_nan=False)) for value in values]
            cursor = db.execute(statement, parameters)
            if hints["columns"]:
                test.assertEqual(len(cursor.description), len(hints["columns"]))
                expected_names = ["count"] if member == "count" else names
                test.assertEqual([item[0] for item in cursor.description], expected_names)
            return cursor

        run("createTable")
        run("createTable")
        table = next(row for row in db.execute("PRAGMA table_list") if row["name"] == model.table)
        test.assertEqual(table["strict"], 1)
        info = list(db.execute("PRAGMA table_info(" + quoted(model.table) + ")"))
        test.assertEqual([row["name"] for row in info], [column.storage for column in columns])
        test.assertEqual([row["type"] for row in info], [
            {"Int": "INTEGER", "Float": "REAL", "Bool": "INTEGER", "String": "TEXT"}[column.base]
            for column in columns])
        test.assertEqual([bool(row["notnull"]) for row in info], [not column.optional for column in columns])

        # Reverse an explicit key's insertion order to prove ordering is by key.
        rows = []
        for number in (2, 1):
            values = {column.name: sample(column, number, optional_null=number == 2) for column in columns}
            returned = run("create", [values[column.name] for column in inserted]).fetchone()
            test.assertIsNotNone(returned)
            if key.generated:
                values[key.name] = len(rows) + 1
            test.assertEqual(dict(returned), values)
            rows.append(values)
            test.assertEqual(dict(run("find", [values[key.name]]).fetchone()), values)

        target = rows[1]
        filters = [target[column.name] for column in selected]
        matching = sorted((row for row in rows if all(row[column.name] == target[column.name] for column in selected)),
                          key=lambda row: row[key.name])
        test.assertEqual([dict(row) for row in run("all", filters + [-1])], matching)
        test.assertEqual([dict(row) for row in run("all", filters + [1])], matching[:1])
        test.assertEqual(list(run("all", filters + [0])), [])
        test.assertEqual([dict(row) for row in run("first", filters + [-1, -1])], matching[:1])
        test.assertEqual([dict(row) for row in run("first", filters + [1, 1])], matching[:1])
        test.assertEqual(list(run("first", filters + [0, 0])), [])
        test.assertEqual(run("count", filters + [-1]).fetchone()["count"], len(matching))
        test.assertEqual(run("count", filters + [1]).fetchone()["count"], min(1, len(matching)))
        test.assertEqual(run("count", filters + [0]).fetchone()["count"], 0)

        updated = dict(rows[0])
        for column in columns:
            if not column.key:
                updated[column.name] = sample(column, 3)
        test.assertEqual(run("save", [updated[column.name] for column in columns if not column.key] + [updated[key.name]]).rowcount, 1)
        test.assertEqual(dict(run("find", [updated[key.name]]).fetchone()), updated)
        test.assertEqual(run("delete", [updated[key.name]]).rowcount, 1)
        test.assertIsNone(run("find", [updated[key.name]]).fetchone())
        # A deleted/never-stored key is observable as zero affected rows (X-992).
        test.assertEqual(run("save", [updated[column.name] for column in columns if not column.key] + [updated[key.name]]).rowcount, 0)
        test.assertEqual(run("delete", [updated[key.name]]).rowcount, 0)
        test.assertEqual(db.execute("SELECT COUNT(*) FROM " + quoted(model.table)).fetchone()[0], 1)

        # SQLite itself enforces the enum/Bool domains and STRICT scalar storage.
        for column in inserted:
            invalid = dict(target)
            invalid[key.name] = "bad-key" if key.base == "String" else 100
            if column.enum_variants:
                invalid[column.name] = "NotAVariant"
            elif column.base == "Bool":
                invalid[column.name] = 2
            elif column.base in ("Int", "Float") and not column.key:
                invalid[column.name] = "not a number"
            else:
                continue
            with test.assertRaises(sqlite3.IntegrityError):
                run("create", [invalid[item.name] for item in inserted]).fetchall()

        # Omit defaults in an independent INSERT to exercise the generated DDL.
        db.execute("DELETE FROM " + quoted(model.table))
        required = [column for column in inserted if column.default is None]
        values = {column.name: sample(column, 1) for column in required}
        insertion = "INSERT INTO " + quoted(model.table)
        if required:
            insertion += " (" + ", ".join(quoted(column.storage) for column in required) + ") VALUES ("
            insertion += ", ".join("?" for _ in required) + ")"
        else:
            insertion += " DEFAULT VALUES"
        db.execute(insertion, [values[column.name] for column in required])
        stored = db.execute("SELECT * FROM " + quoted(model.table)).fetchone()
        for column in columns:
            if column.default is not None:
                test.assertEqual(stored[column.storage], column.default_value)


class ModelSql(unittest.TestCase):
    pass


table_tests(ModelSql, "data/statements.json", sql)
