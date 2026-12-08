"""The parse cache over shard 1 of the repository's files (parsing/corpus_parses.py; D-2230)."""
import unittest

from parsing.corpus_parses import shard_case

ParseCacheShard1 = shard_case(1)

if __name__ == "__main__":
    unittest.main()
