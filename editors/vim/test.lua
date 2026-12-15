-- Tests this folder in Neovim 0.11 or later, as someone who follows the guide has it, with the server's diagnostics, a quick fix,
-- formatting and the outline:
--
--     nvim --headless --clean -i NONE -n -u editors/vim/test.lua
--
-- FORTIS_TEST_COMMAND is the command in place of `fortis`, and FORTIS_TEST_FOLDER a folder to write a file in. The gate's `lsp`
-- step (conformance/tools/lsp_check.py) runs it where Neovim is installed. Its last line is `ok`, or why not.
local here = vim.fn.fnamemodify(debug.getinfo(1, "S").source:sub(2), ":p:h")
vim.opt.runtimepath:append(here)
vim.lsp.enable("fortis")
if vim.env.FORTIS_TEST_COMMAND then
  vim.lsp.config("fortis", { cmd = { vim.env.FORTIS_TEST_COMMAND, "lsp" } })
end

local function same(what, got, want)
  assert(vim.deep_equal(got, want), what .. ": " .. vim.inspect(got) .. ", not " .. vim.inspect(want))
end

local function wait(what, holds)
  assert(vim.wait(60000, holds, 20), "never: " .. what)
end

local function run()
  local file = vim.env.FORTIS_TEST_FOLDER .. "/neovim session.ft"
  -- one misspelt name, after characters that are four bytes and two UTF-16 units each, and a line to lay out
  local first = 'pure func twice(total: Int<0..9>) (String, Int) => ("😀😀", totl * 2)'
  vim.fn.writefile({ first, "", "func main() {", "        let pair = twice(1)", "}" }, file)
  vim.cmd.edit(vim.fn.fnameescape(file))
  same("the file's type", { vim.bo.filetype, vim.b.current_syntax, vim.bo.shiftwidth, vim.bo.commentstring }, { "fortis", "fortis", 2, "// %s" })
  wait("a diagnostic", function() return #vim.diagnostic.get(0) > 0 end)
  local d = vim.diagnostic.get(0)[1]
  same("the diagnostic", { d.source, d.code, vim.api.nvim_buf_get_text(0, d.lnum, d.col, d.end_lnum, d.end_col, {}) }, { "fortis", "E-NAM-001", { "totl" } })
  vim.api.nvim_win_set_cursor(0, { d.lnum + 1, d.col })
  vim.lsp.buf.code_action({ apply = true })
  wait("the quick fix", function() return #vim.diagnostic.get(0) == 0 end)
  vim.lsp.buf.format({ timeout_ms = 60000 })
  local laid = { (first:gsub("totl", "total")), "", "func main() {", "  let pair = twice(1)", "}" }
  same("the text, fixed and formatted", vim.api.nvim_buf_get_lines(0, 0, -1, true), laid)
  local names = {}
  local answers = assert(vim.lsp.buf_request_sync(0, "textDocument/documentSymbol", { textDocument = vim.lsp.util.make_text_document_params() }, 60000))
  for _, answer in pairs(answers) do
    for _, symbol in ipairs(answer.result) do names[#names + 1] = symbol.name end
  end
  same("the outline", names, { "twice", "main" })
end

vim.schedule(function()
  local fine, why = pcall(run)
  io.stdout:write(fine and "ok\n" or tostring(why) .. "\n")
  vim.cmd(fine and "qall!" or "cquit 1")
end)
