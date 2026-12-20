import sqlite3
con=sqlite3.connect(r'D:\dev\koishi-mortis\data\mortis.db')
for r in con.execute("select name from sqlite_master where type='table'"):
    t=r[0]
    print('TABLE',t)
    if 'kv' in t.lower():
        for row in con.execute('select * from '+t+' limit 100'):
            print('  ',row)
