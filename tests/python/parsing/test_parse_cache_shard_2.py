"""The parse cache over shard 2 of the repository's files (parsing/corpus_parses.py; D-2230)."""
import unittest

from parsing.corpus_parses import shard_case

ParseCacheShard2 = shard_case(2)

if __name__ == "__main__":
    unittest.main()
