from pathlib import Path
from shutil import copyfile, copytree
import sys

repo, work = map(Path, sys.argv[1:])
source = work / 'j1-trial/src'
copytree(repo / 'js/vm/src', source)
trial = Path(__file__).resolve().parent
copyfile(trial / 'j1-trial.rs', source / 'aot_trial.rs')
wrapper = work / 'j1-trial/rustc-wrapper'
copyfile(trial / 'j1-rustc-wrapper', wrapper)
wrapper.chmod(0o755)


def replace(file, anchor, replacement):
    path = source / file
    code = path.read_text()
    assert code.count(anchor) == 1, (file, anchor)
    path.write_text(code.replace(anchor, replacement))


replace('lib.rs', 'mod wire;', 'mod wire;\n#[cfg(test)]\nmod aot_trial;')
replace('lib.rs', '    remaining: u64,', '''    remaining: u64,
    #[cfg(test)]
    j1_trial: Option<aot_trial::J1>,
    #[cfg(test)]
    j1_trial_hits: u64,''')
replace('lib.rs', '            block_debits: 0,', '''            block_debits: 0,
            #[cfg(test)]
            j1_trial: None,
            #[cfg(test)]
            j1_trial_hits: 0,''')
replace('vm.rs',
        '        let p = self.program()?;\n        let boundary = self.frames.len();',
        '''        #[cfg(test)]
        if let Some(answer) = self.j1_trial(func, args) {
            return Ok(answer);
        }
        let p = self.program()?;
        let boundary = self.frames.len();''')
