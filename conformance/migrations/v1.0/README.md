# The v1.0 migration corpus (LR 4.8; X-1246)

v0.x packages, kept in their old forms, that `fortis migrate` moves to edition 1. `migration_check.py` copies each
one and runs `fortisc migrate --backends interpreter,vm,native` on the copy: it must check, test and build the
package before and after, and migrate it. `stated` already states edition 1, so there is nothing to do.

Never migrate these files in place: they are the "before" side of the evidence.
