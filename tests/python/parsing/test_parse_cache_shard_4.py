"""The parse cache over shard 4 of the repository's files (parsing/corpus_parses.py; D-2230)."""
import unittest

from parsing.corpus_parses import shard_case

ParseCacheShard4 = shard_case(4)

if __name__ == "__main__":
    unittest.main()
