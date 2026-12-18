import {crc32, deflateRawSync} from 'node:zlib';

const limit = 4 * 1024 * 1024;

export function packageZip(manifest, files) {
  const declaration = Buffer.from(JSON.stringify(manifest));
  if (declaration.length > 128 * 1024) throw Error('Manifest size limit');
  const entries = [['plugin.json', declaration], ...Object.entries(files)];
  entries.sort(([left], [right]) => Buffer.compare(Buffer.from(left), Buffer.from(right)));
  const names = new Set(), local = [], central = [];
  let offset = 0, expanded = 0;
  for (const [name, bytes] of entries) {
    const folded = name.toLowerCase();
    if (name.length > 240 || names.has(folded) || !/^[A-Za-z0-9_/-]+(?:\.[A-Za-z0-9_-]+)*$/.test(name) ||
        name.split('/').some(part => !part || /^(con|prn|aux|nul|com[0-9]|lpt[0-9])(?:\.|$)/i.test(part))) {
      throw Error('Unsafe or duplicate package path: ' + name);
    }
    names.add(folded);
    expanded += bytes.length;
    if (expanded > limit) throw Error('Package size limit');
    const compressed = deflateRawSync(bytes, {level: 9, strategy: 0});
    const store = compressed.length >= bytes.length || bytes.length > compressed.length * 100;
    const content = store ? bytes : compressed;
    const filename = Buffer.from(name);
    const header = Buffer.alloc(30);
    header.writeUInt32LE(0x04034b50);
    header.writeUInt16LE(20, 4);
    header.writeUInt16LE(0x800, 6);
    header.writeUInt16LE(store ? 0 : 8, 8);
    header.writeUInt16LE(33, 12);
    header.writeUInt32LE(crc32(bytes), 14);
    header.writeUInt32LE(content.length, 18);
    header.writeUInt32LE(bytes.length, 22);
    header.writeUInt16LE(filename.length, 26);
    local.push(header, filename, content);
    const record = Buffer.alloc(46);
    record.writeUInt32LE(0x02014b50);
    record.writeUInt16LE(0x0314, 4);
    header.copy(record, 6, 4);
    record.writeUInt32LE(0o100644 * 65536, 38);
    record.writeUInt32LE(offset, 42);
    central.push(record, filename);
    offset += header.length + filename.length + content.length;
  }
  const directory = Buffer.concat(central);
  if (offset + directory.length + 22 > limit) throw Error('Package size limit');
  const end = Buffer.alloc(22);
  end.writeUInt32LE(0x06054b50);
  end.writeUInt16LE(entries.length, 8);
  end.writeUInt16LE(entries.length, 10);
  end.writeUInt32LE(directory.length, 12);
  end.writeUInt32LE(offset, 16);
  return Buffer.concat([...local, directory, end]);
}
