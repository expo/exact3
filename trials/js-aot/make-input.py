import pathlib
import re
import subprocess

root = pathlib.Path(__file__).resolve().parent / 'input'
# J8 has no escape of names. Evaluate its original initializer with the JS
# build tool, retaining a JS export that can be called by the host.
src = (root / 'j8.source.mjs').read_text()
m = re.fullmatch(r'(.*)export function main\(\)\{return total\}', src, re.S)
assert m
(root / 'j8.fold-step.js').write_text(m[1] + '\nconsole.log(JSON.stringify(total));')
# Lazy J8 keeps the original work intact and memoizes the result once.
lazy = 'let answer;function main(){if(answer===undefined){'+m[1]+'answer=total}return answer}'
(root / 'j8.defer.js').write_text('"use strict";\n'+lazy+'\nglobalThis.main=main;')
folded = subprocess.check_output(['bun', root / 'j8.fold-step.js'], text=True).strip()
assert folded == '64000', folded
(root / 'j8.fold.js').write_text(
    '"use strict";\nfunction main(){return '+folded+'}\nglobalThis.main=main;\n')
(root / 'j8.fold.mjs').write_text('export function main(){return '+folded+'}\n')

# Measure the unchanged allocation, fill and store without the sum.
j7 = (root / 'j7.source.mjs').read_text()
checksum = 'let sum=0;for(let i=0;i<n;i++)sum+=a[i];return sum'
assert j7.count(checksum) == 1
(root / 'j7.floor.mjs').write_text(j7.replace(checksum, 'return a[n-1]'))
