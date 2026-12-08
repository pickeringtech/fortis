# The Ruby development baseline of the v1.0 CRUD service (PROG-NFR-08; benchmarks/PREREGISTRATION-v1.0.md): plain
# Ruby with the sqlite3 gem, no framework, as a Rack application served by Puma in single mode with one thread:
#
#   ruby benchmarks/crud/ruby/server.rb            serve on 127.0.0.1:$APP__PORT until SIGTERM or SIGINT
#   ruby benchmarks/crud/ruby/server.rb --probe    print a connection's effective settings as JSON (needs the gems)
#   ruby benchmarks/crud/ruby/server.rb --pins     print the pinned gems as JSON (needs no gem)
#   ruby benchmarks/crud/ruby/server.rb --selftest check the logic, the Rack adapter and the metrics with an
#                                                  in-memory store (needs no gem)
#
# It answers benchmarks/crud/fortis's requests with the same statuses, bodies and records, runs the same statements
# (each request opens its own connection with the data kit's settings and `synchronous` FULL, the effective setting
# of Fortis's SQLite), checks every stored row it reads against the model's refinements, and keeps the host's request
# metrics and the data kit's database-operation histogram, written to the file FORTIS_METRICS_FILE names when it
# stops, as the Fortis service's are. It reads the Fortis service's variables: APP__PORT (8080), APP__API_KEY
# (required), APP__DATABASE_PATH (crud.db) under FORTIS_DEV_ROOT (the working directory). The gems are pinned
# exactly (`GEMS`) and activated before they are loaded, so another installed version is never used.
require "json"
require "openssl"
require "securerandom"

module Crud
  # The gems and their exact versions: what the preregistration names. They are installed into build/bench/ruby-gems
  # before the run (never system-wide); crud_bench.py checks them and never installs anything.
  GEMS = { "nio4r" => "2.7.4", "puma" => "6.6.0", "sqlite3" => "2.6.0" }.freeze

  CREATE_TABLE = 'CREATE TABLE IF NOT EXISTS "items" ("id" INTEGER NOT NULL PRIMARY KEY, "name" TEXT NOT NULL, "stock" INTEGER NOT NULL) STRICT'
  FIND = 'SELECT "id" AS "id", "name" AS "name", "stock" AS "stock" FROM "items" WHERE "id" = ? ORDER BY "id" LIMIT 1'
  COUNT = 'SELECT COUNT(*) AS "count" FROM (SELECT "id" FROM "items" ORDER BY "id" LIMIT ?)'
  CREATE = 'INSERT INTO "items" ("name", "stock") VALUES (?, ?) RETURNING "id" AS "id", "name" AS "name", "stock" AS "stock"'
  SAVE = 'UPDATE "items" SET "name" = ?, "stock" = ? WHERE "id" = ?'
  DELETE = 'DELETE FROM "items" WHERE "id" = ?'
  TITLES = { 401 => "Unauthorized", 404 => "Not Found", 405 => "Method Not Allowed", 409 => "Conflict",
             422 => "Unprocessable Content", 500 => "Internal Server Error", 503 => "Service Unavailable" }.freeze
  MAX_ID = 2**63 - 1

  def self.pin_gems!
    GEMS.each { |name, version| gem name, "= #{version}" }
  end

  # A refused request: its status, its problem code, the parameter a 422 names and any extra headers.
  class Problem < StandardError
    attr_reader :status, :code, :parameter, :headers

    def initialize(status, code, parameter = nil, headers = {})
      super(code)
      @status, @code, @parameter, @headers = status, code, parameter, headers
    end
  end

  # A stored row outside the model's refinements, with the decoder's detail.
  class BadRow < StandardError; end

  # The host's request metrics and the data kit's database-operation histogram (fortis-runtime's metrics.rs): the
  # same families, labels, buckets and update points, under one mutex, and the host's exposition text.
  class Metrics
    BUCKETS = [["0.005", 5_000_000], ["0.01", 10_000_000], ["0.025", 25_000_000], ["0.05", 50_000_000],
               ["0.1", 100_000_000], ["0.25", 250_000_000], ["0.5", 500_000_000], ["1", 1_000_000_000],
               ["2.5", 2_500_000_000], ["5", 5_000_000_000], ["10", 10_000_000_000]].freeze
    CLIENT_BUCKETS = [["0.001", 1_000_000], ["0.005", 5_000_000], ["0.01", 10_000_000], ["0.05", 50_000_000],
                      ["0.1", 100_000_000], ["0.5", 500_000_000], ["1", 1_000_000_000], ["5", 5_000_000_000],
                      ["10", 10_000_000_000]].freeze
    METHODS = %w[GET HEAD POST PUT PATCH DELETE OPTIONS].freeze

    def initialize
      @lock = Mutex.new
      @requests, @durations, @in_flight, @failures, @database = {}, {}, {}, {}, {}
    end

    def started(route)
      @lock.synchronize { @in_flight[route] = @in_flight.fetch(route, 0) + 1 }
    end

    def finished(method, route, status, ns, failure)
      method = METHODS.include?(method) ? method : "other"
      @lock.synchronize do
        @in_flight[route] = [@in_flight.fetch(route, 0) - 1, 0].max
        key = [method, route, status.to_s]
        @requests[key] = @requests.fetch(key, 0) + 1
        observe(@durations[[method, route]] ||= new_histogram(BUCKETS), BUCKETS, ns)
        if failure
          key = [route, failure]
          @failures[key] = @failures.fetch(key, 0) + 1
        end
      end
    end

    def db(operation, collection, ns)
      @lock.synchronize { observe(@database[[operation, collection]] ||= new_histogram(CLIENT_BUCKETS), CLIENT_BUCKETS, ns) }
    end

    # Runs the block as one database operation, observed however it ends.
    def operation(name, collection)
      begun = Process.clock_gettime(Process::CLOCK_MONOTONIC, :nanosecond)
      yield
    ensure
      db(name, collection, Process.clock_gettime(Process::CLOCK_MONOTONIC, :nanosecond) - begun)
    end

    def exposition
      @lock.synchronize do
        out = []
        family = ->(name, kind, help) { out << "# HELP #{name} #{help}" << "# TYPE #{name} #{kind}" }
        family.("http_requests_total", "counter", "Requests answered, by method, route template and status.")
        @requests.sort.each { |(m, r, s), n| out << "http_requests_total#{labels(method: m, route: r, status: s)} #{n}" }
        name = "http_request_duration_seconds"
        family.(name, "histogram", "Time to answer a request, by method and route template.")
        @durations.sort.each { |(m, r), h| histogram(out, name, { method: m, route: r }, BUCKETS, h) }
        family.("http_requests_in_flight", "gauge", "Requests being answered, by route template.")
        @in_flight.sort.each { |r, n| out << "http_requests_in_flight#{labels(route: r)} #{n}" }
        family.("http_request_failures_total", "counter", "Requests that failed, by route template and failure code.")
        @failures.sort.each { |(r, c), n| out << "http_request_failures_total#{labels(route: r, code: c)} #{n}" }
        unless @database.empty?
          name = "db_client_operation_duration_seconds"
          family.(name, "histogram", "Time for a database operation, by system, operation and collection.")
          @database.sort.each { |(o, c), h| histogram(out, name, { system: "sqlite", operation: o, collection: c }, CLIENT_BUCKETS, h) }
        end
        out.join("\n") + "\n"
      end
    end

    private

    def new_histogram(bounds) = { buckets: Array.new(bounds.size, 0), count: 0, sum: 0 }

    def observe(h, bounds, ns)
      bounds.each_with_index { |(_, bound), i| h[:buckets][i] += 1 if ns <= bound }
      h[:count] += 1
      h[:sum] += ns
    end

    def histogram(out, name, pairs, bounds, h)
      bounds.each_with_index { |(le, _), i| out << "#{name}_bucket#{labels(**pairs, le: le)} #{h[:buckets][i]}" }
      out << "#{name}_bucket#{labels(**pairs, le: '+Inf')} #{h[:count]}"
      out << "#{name}_sum#{labels(**pairs)} #{Crud.seconds(h[:sum])}"
      out << "#{name}_count#{labels(**pairs)} #{h[:count]}"
    end

    def labels(**pairs)
      "{" + pairs.map { |k, v| %(#{k}="#{v.to_s.gsub('\\') { '\\\\' }.gsub('"', '\\"').gsub("\n", '\\n')}") }.join(",") + "}"
    end
  end

  # The item body: an unknown key first, then `name` and `stock` in that order, each decoded and range-checked.
  def self.item_body(text)
    data = begin
      JSON.parse(text)
    rescue JSON::ParserError, EncodingError
      raise Problem.new(422, "codec.invalid", "item")
    end
    raise Problem.new(422, "codec.invalid", "item") unless data.is_a?(Hash)
    raise Problem.new(422, "codec.unknown_field", "item") unless (data.keys - %w[name stock]).empty?
    name = data["name"]
    raise Problem.new(422, "codec.invalid", "item") unless name.is_a?(String) && name.valid_encoding?
    raise Problem.new(422, "refinement.out_of_range", "item") unless (1..40).cover?(name.length)
    stock = data["stock"]
    raise Problem.new(422, "codec.invalid", "item") unless stock.is_a?(Integer) && stock.bit_length < 64
    raise Problem.new(422, "refinement.out_of_range", "item") unless (0..1_000_000).cover?(stock)
    { "name" => name, "stock" => stock }
  end

  # A stored row as the model decodes it: `id` positive, `name` 1 to 40 scalars, `stock` 0 to 1,000,000, in that order.
  def self.checked(row)
    id, name, stock = row
    raise BadRow, "integer outside 1.." unless id.is_a?(Integer) && id >= 1
    scalars = name.is_a?(String) ? name.length : -1
    raise BadRow, "string of #{scalars} scalars outside 1..40" unless (1..40).cover?(scalars)
    raise BadRow, "integer outside 0..1000000" unless stock.is_a?(Integer) && (0..1_000_000).cover?(stock)
    { "id" => id, "name" => name, "stock" => stock }
  end

  # [route template, action, id, Allow] for a method and path; the template is "unmatched" when none matches.
  def self.route(method, path)
    if path == "/items"
      action = { "GET" => :count, "POST" => :create }[method]
      return ["/items", action, nil, "GET, POST"]
    end
    m = %r{\A/items/([1-9][0-9]*)\z}.match(path)
    return ["unmatched", nil, nil, nil] unless m && m[1].to_i <= MAX_ID
    action = { "GET" => :read, "PUT" => :update, "DELETE" => :delete }[method]
    ["/items/{id}", action, m[1].to_i, "DELETE, GET, PUT"]
  end

  # Decimal seconds, exactly, without trailing zeros: the access record's `duration`.
  def self.seconds(ns)
    whole, frac = ns.divmod(1_000_000_000)
    frac.zero? ? whole.to_s : "#{whole}.#{format('%09d', frac).sub(/0+\z/, '')}"
  end

  def self.access_record(request, method, route, status, ns, failure)
    failed = failure ? %("failure": "#{failure}", ) : ""
    %({"duration": "#{seconds(ns)}", #{failed}"kind": "access", "method": #{JSON.generate(method)}, "request": "#{request}", ) +
      %("route": "#{route}", "rule": "PLAT-04-06", "status": #{status},"client":"127.0.0.1","scheme":"http" }\n)
  end

  def self.failure_record(detail)
    %({"code": "refinement.out_of_range", "kind": "runtime-failure", "payload": {"detail": #{JSON.generate(detail)}}, "rule": "LANG-10-06"}\n)
  end

  def self.problem_body(status, code, request, parameter)
    body = { "type" => "about:blank", "title" => TITLES.fetch(status, "Error"), "status" => status, "code" => code, "requestId" => request }
    body["parameter"] = parameter if parameter
    JSON.generate(body)
  end

  # The request logic over a store with `count`, `find(id)`, `create(name, stock)`, `save(id, name, stock)` (rows
  # changed) and `delete(id)` (rows changed); `open` yields one per request. Returns [status, headers, body] and
  # writes the records with `log`.
  class App
    attr_reader :metrics

    def initialize(key, open, log, metrics = Metrics.new)
      @key, @open, @log, @metrics = key, open, log, metrics
    end

    def call(method, path, headers, body_text)
      started = Process.clock_gettime(Process::CLOCK_MONOTONIC, :nanosecond)
      request = SecureRandom.hex(16)
      route, status, out, failure, extra = serve(method, path, headers, body_text, request)
      type = failure ? "application/problem+json" : "application/json"
      text = failure ? Crud.problem_body(status, failure, request, out) : JSON.generate(out)
      elapsed = Process.clock_gettime(Process::CLOCK_MONOTONIC, :nanosecond) - started
      @metrics.finished(method, route, status, elapsed, failure)
      @log.call(Crud.access_record(request, method, route, status, elapsed, failure))
      [status, { "content-type" => type, "x-request-id" => request }.merge(extra || {}), text]
    end

    private

    def serve(method, path, headers, body_text, request)
      route, action, id, allow = Crud.route(method, path)
      @metrics.started(action ? route : "unmatched")
      return [route, 404, nil, "http.not_found"] if route == "unmatched"
      return ["unmatched", 405, nil, "http.method_not_allowed", { "allow" => allow }] unless action

      given = headers["x-api-key"]
      unless given && !@key.empty? && given.bytesize == @key.bytesize && OpenSSL.fixed_length_secure_compare(given, @key)
        reason = given ? "auth.unknown_key" : "auth.missing"
        @log.call(%({"fields": {"reason": "#{reason}"}, "function": "host", "kind": "log", "level": "warn", "message": "authentication refused", "request": "#{request}", "route": "#{route}", "rule": "LANG-13-04"}\n))
        return [route, 401, nil, "http.unauthorized", { "www-authenticate" => "Bearer" }]
      end
      begin
        body = %i[create update].include?(action) ? Crud.item_body(body_text || "") : nil
        @open.call do |store|
          case action
          when :count then [route, 200, { "count" => store.count }]
          when :read
            item = store.find(id)
            item ? [route, 200, item] : [route, 404, nil, "crud.no_such_item"]
          when :create then [route, 201, store.create(body["name"], body["stock"])]
          when :update
            next [route, 404, nil, "crud.no_such_item"] unless store.find(id)
            next [route, 409, nil, "data.conflict"] unless store.save(id, body["name"], body["stock"]) == 1

            [route, 200, { "id" => id, "name" => body["name"], "stock" => body["stock"] }]
          else
            next [route, 404, nil, "crud.no_such_item"] unless store.find(id)
            next [route, 409, nil, "data.conflict"] unless store.delete(id) == 1

            [route, 200, { "id" => id }]
          end
        end
      rescue Problem => e
        [route, e.status, e.parameter, e.code]
      rescue BadRow => e
        @log.call(Crud.failure_record(e.message))
        [route, 500, nil, "data.bad_row"]
      rescue StandardError => e
        status, code = Crud.data_failure(e)
        [route, status, nil, code]
      end
    end
  end

  # The Rack application Puma serves: every method reaches App, which routes it (a 405 names the methods allowed).
  class RackApp
    def initialize(app)
      @app = app
    end

    def call(env)
      input = env["rack.input"]
      body = input&.read
      status, headers, text = @app.call(env["REQUEST_METHOD"], env["PATH_INFO"], { "x-api-key" => env["HTTP_X_API_KEY"] }, body)
      [status, headers, [text]]
    end
  end

  # A data failure's status and problem code, by the sqlite3 gem's exception class.
  def self.data_failure(e)
    case e.class.name
    when "SQLite3::BusyException", "SQLite3::LockedException" then [503, "data.busy"]
    when "SQLite3::ConstraintException" then [409, "data.conflict"]
    else [503, "data.unavailable"]
    end
  end

  # The SQLite store: one connection per request, with the data kit's settings, every operation observed.
  class Store
    def self.connect(path, metrics, create: false)
      metrics.operation("CONNECT", "") do
        stat = begin
          File.lstat(path)
        rescue SystemCallError
          nil
        end
        raise Problem.new(503, "data.unavailable") unless stat&.file? || (create && stat.nil?)

        flags = SQLite3::Constants::Open::READWRITE
        flags |= SQLite3::Constants::Open::CREATE if create
        db = SQLite3::Database.new(path, flags: flags)
        begin
          db.busy_timeout = 5000
          db.execute("PRAGMA trusted_schema = OFF")
          db.execute("PRAGMA cell_size_check = ON")
          db.execute("PRAGMA foreign_keys = ON")
          db.execute("PRAGMA synchronous = FULL")
          raise Problem.new(503, "data.unavailable") unless db.get_first_value("PRAGMA journal_mode=WAL").to_s.casecmp?("wal")
        rescue StandardError
          db.close
          raise
        end
        db
      end
    end

    def self.open(path, metrics)
      db = connect(path, metrics)
      begin
        yield new(db, metrics)
      ensure
        db.close
      end
    end

    # What the Fortis service does when it starts: open the file (creating it when missing) and check it, then
    # connect and create the table when it is missing.
    def self.create_table(path, metrics)
      connect(path, metrics, create: true).close
      db = connect(path, metrics)
      metrics.operation("CREATE", "items") { db.execute(CREATE_TABLE) }
      db.close
    end

    def initialize(db, metrics)
      @db, @metrics = db, metrics
    end

    def count = @metrics.operation("SELECT", "") { @db.get_first_value(COUNT, [-1]) }

    def find(id)
      row = @metrics.operation("SELECT", "items") { @db.get_first_row(FIND, [id]) }
      row && Crud.checked(row)
    end

    def create(name, stock)
      Crud.checked(@metrics.operation("INSERT", "items") { @db.execute(CREATE, [name, stock]).first })
    end

    def save(id, name, stock)
      @metrics.operation("UPDATE", "items") { @db.execute(SAVE, [name, stock, id]) }
      @db.changes
    end

    def delete(id)
      @metrics.operation("DELETE", "items") { @db.execute(DELETE, [id]) }
      @db.changes
    end
  end

  def self.config
    key = ENV.fetch("APP__API_KEY", "")
    root = ENV["FORTIS_DEV_ROOT"].to_s.empty? ? "." : ENV["FORTIS_DEV_ROOT"]
    [key, File.join(root, ENV.fetch("APP__DATABASE_PATH", "crud.db")), Integer(ENV.fetch("APP__PORT", "8080"))]
  end

  def self.serve
    pin_gems!
    require "sqlite3"
    require "puma"
    require "puma/configuration"
    require "puma/launcher"
    key, path, port = config
    abort "server.rb: APP__API_KEY is required" if key.empty?
    metrics = Metrics.new
    Store.create_table(path, metrics)
    # the registry's exposition, however the service stops, as the Fortis host writes its own
    at_exit do
      file = ENV["FORTIS_METRICS_FILE"].to_s
      File.write(file, metrics.exposition) unless file.empty?
    end
    log = ->(line) { $stderr.write(line) }
    app = RackApp.new(App.new(key, ->(&blk) { Store.open(path, metrics, &blk) }, log, metrics))
    conf = Puma::Configuration.new do |c|
      c.bind "tcp://127.0.0.1:#{port}"
      c.threads 1, 1
      c.workers 0
      c.environment "development"
      c.log_requests false
      c.app app
    end
    # Puma's own start and stop lines go nowhere: the server's output is its records alone, which the apparatus reads
    # strictly (crud_bench.py's `parse_output`), as the other services' is; a failure shows in the answers and records
    Puma::Launcher.new(conf, log_writer: Puma::LogWriter.null).run
  end

  # The effective settings of a connection this service opens, and the interpreter's and gems' versions.
  def self.probe
    pin_gems!
    require "sqlite3"
    _, path, = config
    db = Store.connect(path, Metrics.new)
    out = { "implementation" => "ruby", "ruby" => RUBY_DESCRIPTION, "sqlite_version" => db.get_first_value("SELECT sqlite_version()"),
            "yjit" => defined?(RubyVM::YJIT) ? RubyVM::YJIT.enabled? : false,
            "gems" => GEMS.keys.to_h { |g| [g, Gem.loaded_specs[g]&.version.to_s] } }
    %w[synchronous journal_mode wal_autocheckpoint cache_size page_size busy_timeout foreign_keys trusted_schema
       cell_size_check temp_store mmap_size].each { |p| out[p] = db.get_first_value("PRAGMA #{p}") }
    out["compile_options"] = db.execute("PRAGMA compile_options").map(&:first)
    db.close
    puts JSON.generate(out)
  end

  # The request logic, the Rack adapter and the metrics, against an in-memory store, with the cases the contract fixes.
  def self.selftest
    require "stringio"
    rows = {}
    next_id = 0
    store = Object.new
    store.define_singleton_method(:count) { rows.size }
    store.define_singleton_method(:find) { |id| rows[id] && Crud.checked([id, rows[id]["name"], rows[id]["stock"]]) }
    store.define_singleton_method(:create) { |n, s| next_id += 1; rows[next_id] = { "id" => next_id, "name" => n, "stock" => s } }
    store.define_singleton_method(:save) { |id, n, s| rows[id] ? (rows[id] = { "id" => id, "name" => n, "stock" => s }; 1) : 0 }
    store.define_singleton_method(:delete) { |id| rows.delete(id) ? 1 : 0 }
    lines = []
    metrics = Metrics.new
    app = App.new("k", ->(&blk) { blk.call(store) }, ->(l) { lines << l }, metrics)
    ok = { "x-api-key" => "k" }
    check = lambda do |want, got|
      raise "expected #{want.inspect}, got #{got.inspect}" unless want == got
    end
    status, headers, text = app.call("POST", "/items", ok, '{"name":"a\"b\\\\c/dé\\n\\u0001","stock":5}')
    check.call([201, "application/json", %({"id":1,"name":"a\\"b\\\\c/dé\\n\\u0001","stock":5})], [status, headers["content-type"], text])
    check.call([200, %({"id":1,"name":"tea","stock":7})], app.call("PUT", "/items/1", ok, '{"stock":7,"name":"tea"}').values_at(0, 2))
    check.call([200, %({"count":1})], app.call("GET", "/items", ok, nil).values_at(0, 2))
    check.call([200, %({"id":1})], app.call("DELETE", "/items/1", ok, nil).values_at(0, 2))
    status, headers, text = app.call("DELETE", "/items/1", ok, nil)
    check.call([404, "application/problem+json"], [status, headers["content-type"]])
    check.call(%({"type":"about:blank","title":"Not Found","status":404,"code":"crud.no_such_item","requestId":"#{headers['x-request-id']}"}), text)
    { '{"name":"a","stock":5,"x":1}' => "codec.unknown_field", '{"x":1}' => "codec.unknown_field",
      '{"name":"","stock":5}' => "refinement.out_of_range", "{\"name\":\"#{'x' * 41}\",\"stock\":1}" => "refinement.out_of_range",
      '{"name":"a","stock":-1}' => "refinement.out_of_range", '{"name":"a","stock":1000001}' => "refinement.out_of_range",
      "nope" => "codec.invalid", "[]" => "codec.invalid", '{"stock":5}' => "codec.invalid", '{"name":"a","stock":"5"}' => "codec.invalid",
      '{"name":"a","stock":5.0}' => "codec.invalid", '{"name":"a","stock":1e2}' => "codec.invalid", '{"name":null,"stock":1}' => "codec.invalid",
      '{"name":"","stock":"a"}' => "refinement.out_of_range" }.each do |body, code|
      status, _, text = app.call("POST", "/items", ok, body)
      check.call([422, code, "item"], [status, JSON.parse(text)["code"], JSON.parse(text)["parameter"]])
    end
    check.call(201, app.call("POST", "/items", ok, "{\"name\":\"#{"é" * 40}\",\"stock\":1}")[0])
    status, headers, = app.call("GET", "/items/1", { "x-api-key" => "wrong" }, nil)
    check.call([401, "Bearer"], [status, headers["www-authenticate"]])
    check.call(401, app.call("GET", "/items/1", {}, nil)[0])
    check.call(401, app.call("GET", "/items/1", { "x-api-key" => "kk" }, nil)[0])
    %w[/items/0 /items/abc /items/-1 /items/01 /items/9223372036854775808 /nothing].each do |p|
      check.call([404, "http.not_found"], app.call("GET", p, ok, nil).then { |s, _, t| [s, JSON.parse(t)["code"]] })
    end
    check.call([405, "DELETE, GET, PUT"], app.call("PATCH", "/items/1", ok, "{}").then { |s, h, _| [s, h["allow"]] })
    # a stored row outside the model is a 500 problem and a runtime-failure record, on a read, an update and a delete
    rows[90] = { "id" => 90, "name" => "", "stock" => 1 }
    rows[91] = { "id" => 91, "name" => "ok", "stock" => 1_000_001 }
    check.call([500, "data.bad_row"], app.call("GET", "/items/90", ok, nil).then { |s, _, t| [s, JSON.parse(t)["code"]] })
    check.call(500, app.call("PUT", "/items/91", ok, '{"name":"a","stock":1}')[0])
    check.call(500, app.call("DELETE", "/items/90", ok, nil)[0])
    check.call(%({"code": "refinement.out_of_range", "kind": "runtime-failure", "payload": {"detail": "string of 0 scalars outside 1..40"}, "rule": "LANG-10-06"}\n),
               lines.find { |l| l.include?("runtime-failure") })
    check.call(true, lines.any? { |l| l.include?('"detail": "integer outside 0..1000000"') })
    check.call({ "id" => 3, "name" => "é" * 40, "stock" => 0 }, checked([3, "é" * 40, 0]))
    # the Rack adapter hands every method to the application, DELETE and PATCH included (WEBrick's ProcHandler did not)
    rack = RackApp.new(app)
    env = ->(method, path, body = "") { { "REQUEST_METHOD" => method, "PATH_INFO" => path, "HTTP_X_API_KEY" => "k", "rack.input" => StringIO.new(body) } }
    created = JSON.parse(rack.call(env.("POST", "/items", '{"name":"r","stock":2}'))[2].first)["id"]
    check.call([200, %({"id":#{created}})], rack.call(env.("DELETE", "/items/#{created}")).then { |s, _, b| [s, b.first] })
    check.call([405, "GET, POST"], rack.call(env.("PATCH", "/items")).then { |s, h, _| [s, h["allow"]] })
    status, headers, body = rack.call(env.("GET", "/items"))
    check.call([200, true, true], [status, headers.keys.all? { |k| k == k.downcase }, body.is_a?(Array) && body.all?(String)])
    check.call("0.00021891", seconds(218_910))
    check.call("2", seconds(2_000_000_000))
    check.call(%({"duration": "0.002407572", "kind": "access", "method": "GET", "request": "ab", "route": "/items", "rule": "PLAT-04-06", "status": 200,"client":"127.0.0.1","scheme":"http" }\n),
               access_record("ab", "GET", "/items", 200, 2_407_572, nil))
    check.call(true, lines.any? { |l| l.include?('"message": "authentication refused"') && l.include?('"reason": "auth.missing"') })
    # the metrics: the host's families and text, and every request counted under its route
    m = Metrics.new
    m.started("/items")
    m.db("CONNECT", "", 300_000)
    m.db("SELECT", "", 2_000_000)
    m.finished("GET", "/items", 200, 3_000_000, nil)
    m.started("unmatched")
    m.finished("BREW", "unmatched", 405, 60_000, "http.method_not_allowed")
    text = m.exposition
    check.call(true, text.start_with?(%(# HELP http_requests_total Requests answered, by method, route template and status.\n# TYPE http_requests_total counter\nhttp_requests_total{method="GET",route="/items",status="200"} 1\nhttp_requests_total{method="other",route="unmatched",status="405"} 1\n)))
    check.call(true, text.include?(%(http_request_duration_seconds_sum{method="GET",route="/items"} 0.003\nhttp_request_duration_seconds_count{method="GET",route="/items"} 1\n)))
    check.call(true, text.include?(%(http_requests_in_flight{route="/items"} 0\nhttp_requests_in_flight{route="unmatched"} 0\n)))
    check.call(true, text.include?(%(http_request_failures_total{route="unmatched",code="http.method_not_allowed"} 1\n)))
    check.call(true, text.include?(%(db_client_operation_duration_seconds_bucket{system="sqlite",operation="CONNECT",collection="",le="0.001"} 1\n)))
    check.call(true, text.end_with?(%(db_client_operation_duration_seconds_count{system="sqlite",operation="SELECT",collection=""} 1\n)))
    check.call(false, Metrics.new.exposition.include?("db_client"))
    counted = metrics.exposition.lines.grep(/\Ahttp_requests_total/).sum { |l| l.split.last.to_i }
    check.call(lines.count { |l| l.include?('"kind": "access"') }, counted)
    puts "selftest: passed"
  end
end

if $PROGRAM_NAME == __FILE__
  if ARGV.include?("--selftest") then Crud.selftest
  elsif ARGV.include?("--pins") then puts JSON.generate(Crud::GEMS)
  elsif ARGV.include?("--probe") then Crud.probe
  else Crud.serve
  end
end
