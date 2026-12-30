import struct
import unittest
import zlib

from vma2_aux import initialize_ean


class AuxiliaryStorage(unittest.TestCase):
    def test_blank_ean_only(self):
        aux = bytearray(32 << 20)
        aux[(26 << 20) - 1] = 123
        image = initialize_ean(aux)
        self.assertEqual(len(image), len(aux))
        page = image[26 << 20:][:4096]
        self.assertEqual(struct.unpack_from("<5I", page),
                         (1, 0xeaeaeaea, 0, 6 << 20, 4096))
        self.assertEqual(page[20:4092], bytes(4072))
        self.assertEqual(struct.unpack_from("<I", page, 4092)[0],
                         zlib.crc32(page[:4092]))
        image[26 << 20:(26 << 20) + 4096] = bytes(4096)
        self.assertEqual(image, aux)

    def test_refuse_nonempty_or_truncated_region(self):
        aux = bytearray(32 << 20)
        aux[-1] = 1
        with self.assertRaises(ValueError):
            initialize_ean(aux)
        with self.assertRaises(ValueError):
            initialize_ean(b"")


if __name__ == "__main__":
    unittest.main()
