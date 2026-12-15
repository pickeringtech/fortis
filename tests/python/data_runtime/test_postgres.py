"""PostgreSQL for `fortis.data` (X-1407): the interpreter's client (interpreter/postgres.py) against the shared tables
that fortis-runtime's client passes too (tests/cases/data: postgres_url, postgres_errors, postgres_values,
postgres_split, migration_files, postgres_wire), with no server: the wire transcripts play against the scripted server
(tests/python/data_runtime/postgres_server.py), as fortis-runtime's tests/postgres.rs plays them.

With `FORTIS_POSTGRES_URL` naming a server, the engine itself too: each test in a database of its own, made and
dropped by the test (the URL's user needs CREATEDB; nothing else is touched). Without it those tests say loudly that
they did not run."""
import json
import os
import subprocess
import sys
import threading
import time
import unittest
import uuid
from urllib.parse import quote

from support import ROOT, read_cases, table_tests
from interpreter import data, postgres, request_limits


def outcome_of(error):
    return [error.kind, error.detail]


# ---- the shared tables, with no server -----------------------------------------------------------------------------

class Urls(unittest.TestCase):
    pass


def url_row(test, text, expect):
    if "failure" in expect:
        with test.assertRaises(data.DataError) as caught:
            postgres.parse_url(text)
        test.assertEqual(outcome_of(caught.exception), ["Unavailable", expect["failure"]])
        return
    t = postgres.parse_url(text)
    test.assertEqual((t.user, t.password, t.host, t.port, t.database, t.tls),
                     (expect["user"], expect.get("password"), expect["host"], expect["port"], expect["database"], expect["tls"]))
    test.assertEqual(repr(t), "Target(..)")


table_tests(Urls, "data/postgres_url.json", url_row)


class Errors(unittest.TestCase):
    pass


table_tests(Errors, "data/postgres_errors.json",
            lambda test, sqlstate, expect: test.assertEqual(list(postgres.classify(sqlstate)), expect))


class Values(unittest.TestCase):
    pass


def value_row(test, i, expect):
    def run():
        if "param" in i:
            return postgres.param_text(i["param"], i["hint"])
        cell = i.get("cell")
        return postgres.cell_text(None if cell is None else cell.encode("utf-8"), i["oid"], i["hint"], i["column"])
    if "failure" in expect:
        with test.assertRaises(data.DataError) as caught:
            run()
        e = caught.exception
        test.assertEqual([e.kind, e.column, e.detail], expect["failure"])
    elif "null" in expect:
        test.assertIsNone(run())
    else:
        test.assertEqual(run(), expect["text"])


table_tests(Values, "data/postgres_values.json", value_row)


class Split(unittest.TestCase):
    pass


def split_row(test, sql, expect):
    if isinstance(expect, dict) and "refused" in expect:
        with test.assertRaises(postgres.Refused) as caught:
            postgres.split(1, sql)
        test.assertEqual(str(caught.exception), expect["refused"])
    else:
        test.assertEqual(postgres.split(1, sql), expect)


table_tests(Split, "data/postgres_split.json", split_row)


class MigrationFiles(unittest.TestCase):
    pass


def migration_row(test, i, expect):
    engine = data.POSTGRES if i["engine"] == "postgres" else data.SQLITE
    if expect == "mismatch":
        with test.assertRaises(data.DataError) as caught:
            data.select_migrations(i["names"], engine)
        test.assertEqual(caught.exception.kind, "MigrationMismatch")
    else:
        test.assertEqual([list(p) for p in data.select_migrations(i["names"], engine)], expect)


table_tests(MigrationFiles, "data/migration_files.json", migration_row)


class Pieces(unittest.TestCase):
    def test_scram_matches_the_rfc_7677_vector(self):
        s = postgres.Scram("user", "pencil", "rOprNGfwEbeRWgbNEkqO")
        self.assertEqual(s.client_first(), "n,,n=user,r=rOprNGfwEbeRWgbNEkqO")
        first = "r=rOprNGfwEbeRWgbNEkqO%hvYDpWUa2RaTCAfuxFIlj)hNlF$k0,s=W22ZaJ0SNY7soEsUEjb6gQ==,i=4096"
        self.assertEqual(s.client_final(first),
                         "c=biws,r=rOprNGfwEbeRWgbNEkqO%hvYDpWUa2RaTCAfuxFIlj)hNlF$k0,p=dHzbZapWIk4jUhN+Ute9ytag9zjfMHgsqmmiz7AndVQ=")
        self.assertTrue(s.verify("v=6rriTRBi23WpRR/wtup+mMhUZUn/dB5nLTJRsjl95G4="))
        self.assertFalse(s.verify("v=6rriTRBi23WpRR/wtup+mMhUZUn/dB5nLTJRsjl95G5="))
        self.assertFalse(s.verify("e=invalid-proof"))

    def test_scram_refuses_a_server_first_that_does_not_continue_the_nonce(self):
        for first in ["r=other%x,s=W22ZaJ0SNY7soEsUEjb6gQ==,i=4096", "r=abc,s=W22ZaJ0SNY7soEsUEjb6gQ==,i=4096",
                      "r=abcX,s=!!,i=4096", "r=abcX,s=W22ZaJ0SNY7soEsUEjb6gQ==,i=0", "r=abcX,s=W22ZaJ0SNY7soEsUEjb6gQ==",
                      "r=abcX,s=W22ZaJ0SNY7soEsUEjb6gQ==,i=99999999999"]:
            s = postgres.Scram("", "p", "abc")
            with self.assertRaises(data.DataError) as caught:
                s.client_final(first)
            self.assertEqual(caught.exception.detail, postgres.SCRAM_FAILED, first)

    def test_scram_takes_iteration_counts_from_rfc_7677s_least_to_the_most(self):
        # deep review P0-2: a server first naming 16 777 216 iterations held a core past the connect timeout
        first = "r=abcX,s=W22ZaJ0SNY7soEsUEjb6gQ==,i="
        for count in ["4096", "+4096", "0004096", "600000"]:
            self.assertTrue(postgres.Scram("", "p", "abc").client_final(first + count).startswith("c=biws,r=abcX,p="), count)
        for count in ["4095", "1", "0", "600001", "16777216", "4294967296", "0" * 5000 + "600001", "-4096", "", "+"]:
            with self.assertRaises(data.DataError) as caught:
                postgres.Scram("", "p", "abc").client_final(first + count)
            self.assertEqual(caught.exception.detail, postgres.SCRAM_FAILED, count[:20])

    def test_base64_round_trips_and_refuses_what_is_not_canonical(self):
        for raw in [b"", b"f", b"fo", b"foo", b"foob", b"fooba", b"foobar", b"\xff\xfe\x00"]:
            self.assertEqual(postgres.unb64(postgres.b64(raw)), raw)
        for bad in ["Zm9", "Zm9v=", "Zh==", "Z===", "Zm9v!A==", "===="]:
            self.assertIsNone(postgres.unb64(bad), bad)

    def test_a_nonce_is_24_printable_characters_without_a_comma(self):
        n = postgres.Scram.new_nonce()
        self.assertEqual(len(n), 24)
        self.assertTrue(all(c.isprintable() and c != "," and c != " " for c in n))
        self.assertNotEqual(n, postgres.Scram.new_nonce())

    def test_the_startup_message_names_the_fixed_settings(self):
        m = postgres.startup(postgres.parse_url("postgres://ann@db.example/shop"))
        self.assertEqual(int.from_bytes(m[:4], "big"), len(m))
        self.assertEqual(m[8:], b"user\0ann\0database\0shop\0client_encoding\0UTF8\0application_name\0fortis\0DateStyle\0ISO\0"
                                b"TimeZone\0UTC\0extra_float_digits\x003\0\0")

    def test_the_kit_tables_are_read_from_their_declarations(self):
        # deep review P1-5: one list, which the migration checks of both engines and the raw-block authorizer read
        from interpreter import sessions
        self.assertEqual(data.kit_tables(), ("fortis_migrations", "fortis_sessions", "fortis_openid_flows"))
        for sql in (sessions.POSTGRES_TABLE, data.POSTGRES_MIGRATIONS):
            self.assertTrue(any(sql.startswith(f"CREATE TABLE IF NOT EXISTS {k}(") for k in data.kit_tables()), sql)

    def test_a_statement_binds_at_most_65535_parameters_counted_in_16_bits(self):
        # deep review P1-5: the counts were packed as signed 16 bits, so 32 768 or more failed outside the kit
        frames = postgres.extended("SELECT 1", [25] * 65535, [None] * 65535)
        self.assertEqual(frames[1 + 4 + 1 + len("SELECT 1\0"):][:2], b"\xff\xff", "Parse counts 65535 type OIDs")
        for oids, params in [([25] * 65536, []), ([], [None] * 65536), ([25] * 65536, [None] * 65536)]:
            with self.assertRaises(data.DataError) as caught:
                postgres.extended("SELECT 1", oids, params)
            self.assertEqual(outcome_of(caught.exception), ["Unavailable", postgres.TOO_MANY_PARAMETERS])

    def test_a_message_longer_than_postgresql_reads_is_refused_not_cut_short(self):
        self.assertEqual(postgres.MAX_SENT, (1 << 30) - 2, "PostgreSQL's PQ_LARGE_MESSAGE_LIMIT")
        for sql, params in [("SELECT '" + "x" * 64 + "'", []), ("SELECT $1", ["x" * 64]), ("SELECT $1", ["x" * 200])]:
            with self.assertRaises(data.DataError) as caught:
                postgres.extended(sql, [], params, most=64)
            self.assertEqual(outcome_of(caught.exception), ["Unavailable", postgres.TOO_LARGE], sql)
        self.assertTrue(postgres.extended("SELECT $1", [], ["x" * 32], most=64).startswith(b"P"))

    def test_a_statement_pair_is_chosen_by_engine(self):
        self.assertEqual(data.choose(data.SQLITE, "a", "b"), "a")
        self.assertEqual(data.choose(data.POSTGRES, "a", "b"), "b")
        for engine, pair, message in [(data.POSTGRES, ("a", ""), "name longer than PostgreSQL's 63 bytes"),
                                      (data.SQLITE, ("", "b"), "statement for PostgreSQL on a SQLite database")]:
            with self.assertRaises(data.DataError) as caught:
                data.choose(engine, *pair)
            self.assertEqual(outcome_of(caught.exception), ["Unavailable", message])

    def test_a_sqlite_blocks_statement_is_refused_and_a_models_runs(self):
        # a block runs on its own engine alone (LR 16.3), as fortis-runtime's own_dialect decides; no server is asked
        block = '/*fortis.data {"dialect":"sqlite","params":[],"columns":["Int"],"scalar":true}*/ SELECT 1'
        with self.assertRaises(data.DataError) as caught:
            data.pg_statement(block)
        self.assertEqual(outcome_of(caught.exception), ["Unavailable", "statement for SQLite on a PostgreSQL database"])
        self.assertEqual(data.pg_statement('/*fortis.data {"params":["Int"],"columns":[]}*/ DELETE FROM items WHERE id = $1')[0],
                         "DELETE FROM items WHERE id = $1")
        self.assertEqual(data.pg_statement('/*fortis.data {"dialect":"postgres","params":[],"columns":[]}*/ SELECT 1')[0], "SELECT 1")

    def test_the_network_decides_before_anything_is_looked_up(self):
        from interpreter import egress
        hosts = egress.narrow(None, ["db.internal.example"])
        with self.assertRaises(data.DataError) as caught:
            data.open_postgres("postgres://ann:secret@db.other.example/x", 10, None, hosts, False)
        self.assertEqual(outcome_of(caught.exception), ["NotAllowed", "db.other.example"])
        with self.assertRaises(data.DataError) as caught:
            data.open_postgres("postgres://ann:secret@db.other.example/x", 10, None, None, True)
        self.assertEqual(outcome_of(caught.exception), ["Unreachable", "db.other.example"])
        with self.assertRaises(data.DataError) as caught:
            data.open_postgres("postgres://ann:secret@db.example/x", 0, None, None, False)
        self.assertEqual(outcome_of(caught.exception), ["Unavailable", "poolSize must be between 1 and 64"])

    def test_a_server_that_cannot_be_reached_is_unavailable(self):
        import socket
        with socket.socket() as s:
            s.bind(("127.0.0.1", 0))
            port = s.getsockname()[1]
        with self.assertRaises(data.DataError) as caught:
            data.open_postgres(f"postgres://ann@127.0.0.1:{port}/x?sslmode=disable", 1, None, None, False)
        self.assertEqual(outcome_of(caught.exception), ["Unavailable", "database unavailable"])


class Addresses(unittest.TestCase):
    """The server's host is looked up and judged by the connect function the HTTP client uses (Platform 2.2, X-1420;
    Grok's review of NET, 4): a narrowed `Network` never reaches a listed name's link-local or metadata address, and
    the connection is raced over the addresses checked, from one lookup. The resolver is a table: no network."""

    def config(self, url, hosts, loopback=False, answer=None):
        from interpreter import connect, egress
        asked = []

        def resolver(host, port):
            asked.append(host)
            if answer is None:
                raise AssertionError(f"{host} was looked up")
            return [connect.sockaddr(a, port) for a in answer]
        c = postgres.Config(url, 1, None, None if hosts is None else egress.narrow(None, hosts), loopback)
        c.resolver, c.record = resolver, egress.Scopes()
        return c, asked

    def test_a_listed_name_never_reaches_a_metadata_address(self):
        c, asked = self.config("postgres://app@db.example/app?sslmode=disable", ["db.example"],
                               answer=["169.254.169.254", "64:ff9b::a9fe:a9fe", "fd00:ec2::254", "100.100.100.200"])
        for attempt in (lambda: c.addresses(postgres.Until.within(10)), c.connect):
            with self.assertRaises(data.DataError) as caught:
                attempt()
            self.assertEqual(outcome_of(caught.exception), ["NotAllowed", "db.example"])
        self.assertEqual(asked, ["db.example", "db.example"])

    def test_the_connection_is_raced_over_the_addresses_checked(self):
        from unittest import mock
        from interpreter import connect
        c, asked = self.config("postgres://app@db.example:5433/app?sslmode=disable", ["db.example"],
                               answer=["169.254.169.254", "127.0.0.1", "fd00:ec2::254", "::1"])
        raced = []

        def race(addresses, deadline_ns, connector=None):
            raced.append([connect.text_of(a) for a in addresses])
            raise connect.Unreachable()
        with mock.patch.object(postgres.connecting, "race", race), self.assertRaises(data.DataError) as caught:
            c.connect()
        self.assertEqual(outcome_of(caught.exception), ["Unavailable", "database unavailable"])
        self.assertEqual((raced, asked), ([["127.0.0.1", "::1"]], ["db.example"]))

    def test_a_network_never_narrowed_reaches_every_address(self):
        c, _ = self.config("postgres://app@db.example/app?sslmode=disable", None,
                           answer=["169.254.169.254", "203.0.113.10"])
        from interpreter import connect
        found = c.addresses(postgres.Until.within(10))
        self.assertEqual([connect.text_of(a) for a in found], ["169.254.169.254", "203.0.113.10"])

    def test_localhost_with_a_final_dot_is_loopback_without_a_lookup(self):
        from interpreter import connect
        c, asked = self.config("postgres://app@localhost./app?sslmode=disable", None, loopback=True)
        found = c.addresses(postgres.Until.within(10))
        self.assertEqual(([connect.text_of(a) for a in found], asked), (["127.0.0.1", "::1"], []))


class PoolWakeups(unittest.TestCase):
    """A release that frees several places wakes a waiter for each (deep review P1-5): it woke one, and the others
    slept to POOL_WAIT. fortis-runtime's postgres.rs tests the same."""

    def test_a_release_that_frees_several_places_wakes_a_waiter_for_each(self):
        import socket
        server = socket.create_server(("127.0.0.1", 0))
        self.addCleanup(server.close)
        accepted = []

        def accept():
            while True:
                try:
                    accepted.append(server.accept()[0])
                except OSError:
                    return
        threading.Thread(target=accept, daemon=True).start()
        port = server.getsockname()[1]
        pool = postgres.Pool(postgres.Config(f"postgres://ann@127.0.0.1:{port}/shop?sslmode=disable", 3, None, None, False))
        pool.open = 3                     # every place taken, none idle: an acquire waits
        outcomes = []

        def wait():
            try:
                outcomes.append(pool.acquire())
            except data.DataError as e:
                outcomes.append(outcome_of(e))
        waiters = [threading.Thread(target=wait) for _ in range(2)]
        for w in waiters:
            w.start()
        time.sleep(0.3)
        # two connections idle past IDLE_CLOSE, which the next release closes: with the one it frees, three places
        for _ in range(2):
            a, b = socket.socketpair()
            self.addCleanup(b.close)
            stale = postgres.Conn(a, None, None)
            stale.idle_since = time.monotonic() - postgres.IDLE_CLOSE - 1
            with pool.lock:
                pool.idle.append(stale)
        pool.release(None)
        deadline = time.monotonic() + 2
        while len(accepted) < 2 and time.monotonic() < deadline:
            time.sleep(0.02)
        self.assertEqual(len(accepted), 2, "both waiters connect at once, neither sleeps to POOL_WAIT")
        for s in accepted:
            s.close()                     # the server hangs up: each connect fails, and its waiter returns
        for w in waiters:
            w.join(timeout=30)
        self.assertEqual(outcomes, [["Unavailable", "database unavailable"]] * 2)
        self.assertEqual(pool.open_count(), 0)


# ---- the wire transcripts, against the scripted server -----------------------------------------------------------

class Scripted:
    """The scripted server, which stops when its standard input closes."""

    def __init__(self):
        self.process = subprocess.Popen([sys.executable, "-I", str(ROOT / "tests/python/data_runtime/postgres_server.py")],
                                        cwd=ROOT, stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True, encoding="utf-8")
        self.ports = json.loads(self.process.stdout.readline())

    def record(self, name):
        import socket
        with socket.create_connection(("127.0.0.1", self.ports["control"]), timeout=30) as s:
            s.sendall((name + "\n").encode())
            line = s.makefile("r", encoding="utf-8").readline()
        return json.loads(line)

    def close(self):
        self.process.stdin.close()
        self.process.stdout.close()
        try:
            self.process.wait(timeout=30)
        except subprocess.TimeoutExpired:
            self.process.kill()
            self.process.wait(timeout=30)


class Wire(unittest.TestCase):
    """Every row of tests/cases/data/postgres_wire.json: the outcome, and what the client sent on the row's last
    connection, line by line, as the scripted server read it (fortis-runtime's client is held to the same lines)."""

    @classmethod
    def setUpClass(cls):
        cls.server = Scripted()
        cls.authority = (ROOT / "tests/fixtures/tls/authority.pem").read_text(encoding="utf-8")

    @classmethod
    def tearDownClass(cls):
        cls.server.close()


def wire_row(test, i, expect):
    server = test.server
    tls = i["tls"]
    port = server.ports[i["listener"]]
    password = (":" + quote(i["password"], safe="")) if i.get("password") is not None else ""
    name = test._testMethodName[len("test_"):]
    url = f"postgres://{name}{password}@127.0.0.1:{port}/shop?sslmode={'verify-full' if tls else 'disable'}"
    operation, sql, params = i["operation"], i.get("sql", ""), i.get("params", [])
    deadline = i.get("deadline_ms")
    got = {}
    try:
        database = data.open_postgres(url, 1, test.authority if tls else None, None, False)
    except data.DataError as e:
        got["failure"] = outcome_of(e)
        database = None
    if database is not None and operation == "open":
        got["ok"] = True
        database.pool.close_idle()
    elif database is not None:
        db = database.connect()
        first = None
        with request_limits.activate(None if deadline is None else time.monotonic_ns() + deadline * 1_000_000):
            try:
                if operation in ("query", "query_twice"):
                    first = {"rows": db.query(sql, params)}
                elif operation == "execute":
                    first = {"affected": db.execute(sql, params)}
                elif operation == "transaction":
                    tx = db.begin()
                    try:
                        statement = {"affected": tx.execute(sql, params)}
                    except data.DataError as e:
                        statement = {"failure": outcome_of(e)}
                    try:
                        tx.commit()
                        commit = "ok"
                    except data.DataError as e:
                        commit = outcome_of(e)
                    got["statement"], got["commit"] = statement, commit
                else:
                    test.fail(f"operation {operation}")
            except data.DataError as e:
                first = {"failure_at": "statement", "failure": outcome_of(e)}
        if first:
            got.update(first)
        if operation == "query_twice":
            got["then"] = db.query(sql, params)
        db.close()
        database.pool.close_idle()
    expect = dict(expect)
    sent = expect.pop("sent", None)
    test.assertEqual(got, expect)
    if sent is not None:
        # the server reads the client's Terminate after the client has closed its side
        for _ in range(100):
            record = server.record(name)
            if record == sent:
                break
            time.sleep(0.05)
        test.assertEqual(record, sent, "what the client sent")


table_tests(Wire, "data/postgres_wire.json", wire_row)


class EngineReport(unittest.TestCase):
    """The gate's `postgres` step (conformance/tools/postgres_check.py) reports a failing engine test with each panic's
    message, the line after its place, which says what the assertion saw (D-3171: the gate's log had lost it)."""

    def test_a_panic_is_reported_with_its_message(self):
        import postgres_check
        place = ("thread 'concurrent_create_table_succeeds_everywhere' (3763980) panicked at "
                 "crates/fortis-runtime/tests/postgres.rs:401:5:")
        message = '[Ok(0), Err(DataError { kind: Unavailable, detail: "database unavailable", column: "" }), Ok(0)]'
        lines = ["running 2 tests", "test a_large_result_reads_whole ... ok", "test concurrent_create_table_succeeds_everywhere ... FAILED",
                 "", "failures:", "", "---- concurrent_create_table_succeeds_everywhere stdout ----", "", place, message,
                 "note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace", "", "failures:",
                 "    concurrent_create_table_succeeds_everywhere", "",
                 "test result: FAILED. 1 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.03s"]
        self.assertEqual(postgres_check.failure_lines(lines), [
            "test concurrent_create_table_succeeds_everywhere ... FAILED",
            "---- concurrent_create_table_succeeds_everywhere stdout ----", place, message])
        self.assertEqual(postgres_check.failure_lines(["test result: ok. 2 passed; 0 failed"]), [])


# ---- the engine itself, when FORTIS_POSTGRES_URL names one ---------------------------------------------------------

SERVER = os.environ.get("FORTIS_POSTGRES_URL")
NOT_RUN = "no PostgreSQL server: set FORTIS_POSTGRES_URL"
# a model's table as fortis-runtime's tests/postgres.rs makes it (ITEMS there)
PG_ITEMS = ('/*fortis.data {"params":[],"columns":[]}*/ CREATE TABLE IF NOT EXISTS "items" ("id" bigint GENERATED BY DEFAULT AS '
            'IDENTITY PRIMARY KEY, "name" text COLLATE "C" NOT NULL UNIQUE, "stock" bigint NOT NULL DEFAULT 0 CHECK ("stock" >= 0), '
            '"price" double precision, "ok" boolean NOT NULL DEFAULT FALSE)')


def url_for(admin, database):
    """The admin URL with its database replaced."""
    t = postgres.parse_url(admin)
    host = f"[{t.host}]" if ":" in t.host else t.host
    password = (":" + quote(t.password, safe="")) if t.password is not None else ""
    return f"postgres://{quote(t.user, safe='')}{password}@{host}:{t.port}/{quote(database, safe='')}?sslmode={'verify-full' if t.tls else 'disable'}"


class Fresh:
    """A database of the test's own, made through the admin URL and dropped at the end."""

    def __init__(self):
        self.admin = data.open_postgres(SERVER, 2, None, None, False)
        self.name = "fortis_unit_" + uuid.uuid4().hex[:12]
        db = self.admin.connect()
        try:
            db._session.simple(f'CREATE DATABASE "{self.name}"')
        finally:
            db.close()

    def open(self, size=4):
        return data.open_postgres(url_for(SERVER, self.name), size, None, None, False)

    def drop(self):
        db = self.admin.connect()
        try:
            db._session.simple(f'DROP DATABASE IF EXISTS "{self.name}" WITH (FORCE)')
        finally:
            db.close()
            self.admin.pool.close_idle()


@unittest.skipUnless(SERVER, NOT_RUN)
class Engine(unittest.TestCase):
    def setUp(self):
        self.fresh = Fresh()
        self.addCleanup(self.fresh.drop)

    def test_rows_round_trip_with_hints_and_affected_counts(self):
        database = self.fresh.open()
        db = database.connect()
        self.addCleanup(db.close)
        db.execute('CREATE TABLE t (a bigint PRIMARY KEY, b double precision, c boolean, d text COLLATE "C")', [])
        insert = '/*fortis.data {"params":["Int","Float","Bool","String?"],"columns":[]}*/ INSERT INTO t VALUES ($1, $2, $3, $4)'
        self.assertEqual(db.execute(insert, ["1", "-0.0", "true", '"é"']), 1)
        self.assertEqual(db.execute(insert, ["2", "1.5e300", "false", "null"]), 1)
        rows = db.query('/*fortis.data {"params":[],"columns":["Int","Float","Bool","String?"]}*/ SELECT a, b, c, d FROM t ORDER BY a', [])
        from interpreter.codec import float_text
        self.assertEqual(rows, ['{"a":1,"b":0.0,"c":true,"d":"é"}', '{"a":2,"b":' + float_text(1.5e300) + ',"c":false,"d":null}'])

    def test_engine_refusals_are_the_kit_failures_with_fixed_messages(self):
        database = self.fresh.open()
        db = database.connect()
        self.addCleanup(db.close)
        db.execute('CREATE TABLE t (a bigint PRIMARY KEY, b bigint NOT NULL CHECK (b > 0))', [])
        db.execute("INSERT INTO t VALUES (1, 1)", [])
        for sql, want in [("INSERT INTO t VALUES (1, 1)", ["Conflict", "UNIQUE constraint failed"]),
                          ("INSERT INTO t VALUES (2, NULL)", ["BadRow", "NOT NULL constraint failed"]),
                          ("INSERT INTO t VALUES (3, 0)", ["BadRow", "CHECK constraint failed"]),
                          ("INSERT INTO t VALUES (4, 99999999999999999999)", ["BadRow", "value does not fit its column"])]:
            with self.assertRaises(data.DataError) as caught:
                db.execute(sql, [])
            self.assertEqual(outcome_of(caught.exception), want, sql)

    def test_a_failed_statement_leaves_the_transaction_as_it_was(self):
        database = self.fresh.open()
        db = database.connect()
        self.addCleanup(db.close)
        db.execute("CREATE TABLE t (a bigint PRIMARY KEY)", [])
        tx = db.begin()
        tx.execute("INSERT INTO t VALUES (1)", [])
        with self.assertRaises(data.DataError):
            tx.execute("INSERT INTO t VALUES (1)", [])
        tx.execute("INSERT INTO t VALUES (2)", [])
        tx.commit()
        self.assertEqual(db.query("SELECT a FROM t ORDER BY a", []), ['{"a":1}', '{"a":2}'])

    def test_concurrent_read_check_write_cannot_lose_an_update(self):
        database = self.fresh.open()
        setup = database.connect()
        setup.execute("CREATE TABLE stock (id bigint PRIMARY KEY, left_ bigint NOT NULL)", [])
        setup.execute("INSERT INTO stock VALUES (1, 1)", [])
        setup.close()
        a, b = database.connect(), database.connect()
        self.addCleanup(a.close)
        self.addCleanup(b.close)
        ta, tb = a.begin(), b.begin()
        for t in (ta, tb):
            self.assertEqual(t.query("SELECT left_ FROM stock WHERE id = 1", []), ['{"left_":1}'])
        ta.execute("UPDATE stock SET left_ = left_ - 1 WHERE id = 1", [])
        ta.commit()
        with self.assertRaises(data.DataError) as caught:
            tb.execute("UPDATE stock SET left_ = left_ - 1 WHERE id = 1", [])
            tb.commit()
        self.assertEqual(outcome_of(caught.exception), ["Busy", "database is busy"])
        if not tb._done:
            tb.rollback()

    def test_create_table_refuses_a_table_that_differs(self):
        database = self.fresh.open()
        db = database.connect()
        self.addCleanup(db.close)
        db.execute('CREATE TABLE "items" ("id" bigint NOT NULL PRIMARY KEY, "value" text NOT NULL)', [])
        with self.assertRaises(data.DataError) as caught:
            db.execute('CREATE TABLE IF NOT EXISTS "items" ("id" bigint NOT NULL PRIMARY KEY, "value" bigint NOT NULL)', [])
        self.assertEqual((caught.exception.kind, caught.exception.column, caught.exception.detail), ("BadRow", "value", "schema mismatch"))
        self.assertEqual(db.execute('CREATE TABLE IF NOT EXISTS "items" ("id" bigint NOT NULL PRIMARY KEY, "value" text NOT NULL)', []), 0)

    def test_concurrent_create_table_succeeds_however_the_creators_interleave(self):
        """Services starting together each make their tables, and every createTable succeeds, as on SQLite (D-3171):
        rounds of eight connections making one table, their starts spread over a few milliseconds so that some arrive
        while another's creation commits, which PostgreSQL reports as the relation that exists (42P07), a catalogue
        key taken (23505) or the table's type that exists (42710). A failure names its round and connection."""
        database = self.fresh.open(size=8)
        self.addCleanup(database.pool.close_idle)
        rounds, start, failures = 120, threading.Barrier(8, timeout=60), []
        spreads = (0.0002, 0.0004, 0.0006, 0.0008)  # seconds from one connection's start to the next one's

        def make(i):
            db = None
            try:
                db = database.connect()
                for r in range(rounds):
                    start.wait()
                    time.sleep(spreads[r % len(spreads)] * i)
                    try:
                        db.execute(PG_ITEMS.replace('"items"', f'"items_{r}"', 1), [])
                    except data.DataError as e:
                        failures.append(f"round {r}, connection {i}: {outcome_of(e)}")
            except Exception as e:      # the others stop at the next round's start, and say so
                failures.append(f"connection {i}: {e!r}")
                start.abort()
            finally:
                if db is not None:
                    db.close()

        threads = [threading.Thread(target=make, args=(i,)) for i in range(8)]
        for t in threads:
            t.start()
        for t in threads:
            t.join(300)
        self.assertFalse(any(t.is_alive() for t in threads), "a creator did not finish")
        self.assertEqual(failures, [], f"{len(failures)} of {rounds * 8} createTable calls failed")

    def test_the_request_deadline_cancels_the_statement(self):
        database = self.fresh.open()
        db = database.connect()
        self.addCleanup(db.close)
        started = time.monotonic()
        with request_limits.activate(time.monotonic_ns() + 300_000_000):
            with self.assertRaises(data.DataError) as caught:
                db.query("SELECT pg_sleep(30) IS NULL AS slept", [])
        self.assertEqual(outcome_of(caught.exception), ["Busy", "request deadline passed"])
        self.assertLess(time.monotonic() - started, 10)

    def test_pool_size_bounds_the_connections_at_once(self):
        database = self.fresh.open(size=2)
        a, b = database.connect(), database.connect()
        started = time.monotonic()
        with request_limits.activate(time.monotonic_ns() + 400_000_000):
            with self.assertRaises(data.DataError) as caught:
                database.connect()
        self.assertEqual(outcome_of(caught.exception), ["Busy", "request deadline passed"])
        self.assertLess(time.monotonic() - started, 4.5)
        a.close()
        c = database.connect()
        c.close()
        b.close()
        self.assertLessEqual(database.pool.open_count(), 2)

    def test_healthy_connections_are_reused(self):
        database = self.fresh.open(size=4)
        for _ in range(5):
            db = database.connect()
            db.query("SELECT 1 AS n", [])
            db.close()
        self.assertEqual(database.pool.open_count(), 1)


if __name__ == "__main__":
    unittest.main()
