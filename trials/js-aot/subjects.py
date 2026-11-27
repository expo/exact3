import pathlib
root = pathlib.Path(__file__).resolve().parent / 'input'
def contents(name, text):
    path = root / name
    path.write_text(text)
    return str(path.relative_to(root.parent))
number = 'number'
string = 'string'
subjects = dict(
    count=(contents('banana.txt','banana'), number, '3'),
    bell=(contents('tag.txt','t1'), number, '1'),
    tide=('input/tag.txt', number, '7'),
    station=(contents('stations.json','[{"name":"San Jose","minute":640,"north":true},{"name":"Palo Alto","minute":590,"north":true},{"name":"Millbrae","minute":610,"north":true},{"name":"Belmont","minute":600,"north":false}]'), string,
             contents('departures.json','{"first":"Millbrae","departures":[610,640]}')),
    zod=(contents('two.txt','2'), number, '2'),
    effect=('input/two.txt', number, '3'),
    marked=(contents('heading.md','# One'), string, contents('heading.html','<h1>One</h1>\n')),
    j8=('-',number,'64000'),
    j3=('input/j3.json',string,'input/j3.json'),
    j7=('-',number,'50331652'),
    **{'j1-'+str(n):('-', number, str(8192*(19+n))) for n in (1,2,4)},
)
