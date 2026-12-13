import {mountFeedback} from '/feedback.mjs';
const {ports} = await (await fetch('/ports')).json();
for (const [port, spec] of Object.entries(ports)) {
  mountFeedback(document.getElementById(port), {
    port, reasons: spec.reasons, labels: {
      title: spec.label, reason: 'どこで困りましたか？', send: '送る',
      done: '報告を受け付けました。', retry: '届きませんでした。もう一度送れます。'
    },
    async submit(report) {
      const response = await fetch('/api/feedback', {method:'POST',
        headers:{'Content-Type':'application/json'}, body:JSON.stringify(report)});
      if (!response.ok) throw new Error('feedback not accepted');
    }
  });
}
