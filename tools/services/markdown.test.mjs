import assert from 'node:assert/strict';
import {registerHooks} from 'node:module';
import test from 'node:test';

const yaml=import.meta.resolve('yaml');
const hooks=registerHooks({resolve:(name,context,next)=>name==='yaml'?{url:yaml,shortCircuit:true}:next(name,context)});
const {createNote,parseNote}=await import('../../plugins/notes/src/markdown.ts');
hooks.deregister();

test('Identical frontmatter shares no body, identity check or mutable fields',()=>{
  const id='01918360-0001-7000-8000-000000000001';
  const note=createNote(id,'笔记','2026-03-01T00:00:00.000Z','first',['tag']);
  const header=note.source.slice(0,note.bodyStart);
  assert.throws(()=>{note.fields.title='changed'},TypeError);
  assert.throws(()=>note.fields.tags.push('extra'),TypeError);
  const offset=note.ranges.title[0];
  note.ranges.title[0]=0;
  const next=parseNote(header+'second',id);
  assert.equal(next.body,'second');
  assert.equal(next.fields.title,'笔记');
  assert.deepEqual(next.fields.tags,['tag']);
  assert.equal(next.ranges.title[0],offset);
  assert.throws(()=>parseNote(header+'second',id.replace(/1$/,'2')));
  assert.throws(()=>parseNote(header+'\ud800',id));
  assert.throws(()=>parseNote(header.replace('"笔记"','['),id));
  assert.equal(parseNote(header+'third',id).body,'third');
});
