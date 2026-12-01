readings:(2 1 2 1 2 1;3 2 1 3 2 1;2100 950 1975 1075 2000 1025)
invalid:(readings[0];(5#readings[1]),2;readings[2])
targets:1000 2000

report:{[x]
 s:x[0];p:x[1];v:x[2];
 bounded:(&/(s>0)&s<3)&(&/(p>0)&p<4);
 :[bounded;checked[s;p;v];"invalid grid"]}

checked:{[s;p;v]
 key:p+4*s;
 idx:<key;
 :[5 6 7 9 10 11~key[idx];within[s[idx];v[idx]];"invalid grid"]}

within:{[s;v]
 :[&/(v> -1000001)&v<1000001;summary[v-targets[s-1]];"invalid range"]}

summary:{[d]
 totals:+/'(3#d;3 _ d);
 loss:+/d*d;
 hits:+/(d>50)|d< -50;
 5:totals,loss,hits}

too_large:(readings[0];readings[1];1000001,1 _ readings[2])
` 0: (report[readings];report[invalid];report[too_large])
\\
