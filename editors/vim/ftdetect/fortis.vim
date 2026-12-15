" A .ft file is Fortis. (Vim and Neovim otherwise take it for Forth.)
if has('nvim')
  lua vim.filetype.add({ extension = { ft = 'fortis' } })
else
  autocmd BufNewFile,BufRead *.ft set filetype=fortis
endif
