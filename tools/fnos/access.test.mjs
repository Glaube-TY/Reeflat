import { test } from 'node:test'
import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { runInNewContext } from 'node:vm'

const page = readFileSync(new URL('../../crates/reeflat-server/src/native/access.html',import.meta.url),'utf8')
const script = page.split('<script>')[1].split('</script>')[0]
for (const pathname of ['/','/password']) {
  test('native access '+pathname, async()=>{
    const controls = new Map()
    function select(selector) {
      if (!controls.has(selector)) controls.set(selector,{click(){this.onclick()}})
      return controls.get(selector)
    }
    const form = Object.assign(select('form'),{next:{type:'password'},original:{value:'previous'},confirm:{},reset(){}})
    const current = select('#current')
    current.hidden = /<label id="current" hidden>/.test(page)
    assert.equal(current.hidden,true)
    assert.match(page,/\[hidden\]\s*\{\s*display:\s*none\s*!important\s*;?\s*\}/)
    const sent=[]
    runInNewContext(script,{
      crypto, TextEncoder, Uint8Array, document:{querySelector:select}, location:{pathname},
      sessionStorage:{getItem:()=> 'active',removeItem(){}}, setTimeout(){}, clearTimeout(){},
      fetch:async(path,options)=>{
        sent.push([path,JSON.parse(options.body)])
        return {ok:true,status:200,json:()=>({number:'123456789ABC',ready:true})}
      }
    })
    await new Promise(resolve=>setImmediate(resolve))
    assert.equal(form.hidden,false)
    assert.equal(current.hidden,pathname==='/')
    assert.equal(Boolean(form.original.required),pathname==='/password')
    select('#generate').click()
    assert.equal(form.next.value.length,32)
    assert.equal(form.confirm.value,form.next.value)
    form.confirm.value=''
    await form.onsubmit({preventDefault(){}})
    assert.ok(select('#alert').textContent.includes('不一致'))
    form.confirm.value=form.next.value
    await form.onsubmit({preventDefault(){}})
    const [url,body]=sent.at(-1)
    if (pathname==='/'){
      assert.equal(url,'/claim')
      assert.equal(body.challenge,sent[0][1].challenge)
      assert.equal(body.number,'123456789ABC')
      assert.equal(body.action,'finish')
      assert.equal(body.password,form.next.value)
      assert.equal(body.confirm,body.password)
      assert.equal(body.next,undefined)
    } else {
      assert.equal(url,'/api/auth/password')
      assert.deepEqual(body,{password:'previous',next:form.next.value,confirm:form.next.value})
    }
  })
}
