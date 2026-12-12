import '../../../../sdk/plugin/ui.css';
import {applyTheme, connectView} from '../../../../sdk/plugin/browser.js';

const view = connectView();
const form = document.querySelector('form');
const [format, preview] = form.querySelectorAll('button');
const result = form.querySelector('output');
let current;
let submitting = false;
function updateActions() {
  format.disabled = submitting || current?.state !== 'active';
  preview.disabled = format.disabled || current.readOnly;
}
view.onState(state => {
  current = state;
  applyTheme(state.theme);
  document.documentElement.lang = state.language;
  const zh = state.language === 'zh';
  form.querySelector('label').textContent = zh ? '文本' : 'Text';
  format.textContent = zh ? '处理' : 'Format';
  preview.textContent = zh ? '预览' : 'Preview';
  updateActions();
});
form.onsubmit = async event => {
  event.preventDefault();
  const action = event.submitter ?? format;
  if (action.disabled) return;
  submitting = true;
  updateActions();
  try {
    const response = await view.invoke(current.moduleKey + '/' + action.value, {text: form.querySelector('input').value});
    if (action === format) result.value = response.result;
  } catch {
    result.value = current.language === 'zh' ? '操作失败' : 'Operation failed';
  } finally {
    submitting = false;
    updateActions();
  }
};
