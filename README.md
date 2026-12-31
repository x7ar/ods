# ODS

I was bored and wanted something light and easy, with nothing complicated about it, that saves my clips and my friends' without me having to go looking for them.

So I built it in Rust, and all of it is about performance. Most updates will be about how it looks, or purely about speed. That's it, really.

![The home page: both screens keep their last five minutes](docs/en-home.webp)

**[Download the latest version](../../releases/latest)**: get `ODSSetup.exe` and run it. Needs Windows 11 (64-bit). The file is not signed, so Windows may warn you the first time.

| Feature | What it does |
|---|---|
| **Instant replay** | Always keeps the last 30 seconds to 10 minutes of every screen. Something great happened? Press F10 and it is saved. |
| **Every screen its own file** | With its own key, up to 120 frames per second. H.264, HEVC or AV1, encoded by the graphics card. |
| **Every sound its own track** | Game, call, music, browser and microphone apart. Drag a program to the group you want. Each program is recorded as loud as it is, and each group has its own level if you want it louder or quieter in the clip. |
| **Studio** | Camera, moving texts, pictures, keys and mouse, a game controller (Xbox and PlayStation), a 3D character of your own (GLB or VRM) and the song Spotify plays. Windows and whole screens too. Drag, resize, turn and snap, and copy one screen's setup to another. Only in the recording, not in your way. |
| **Hidden programs** | A dark box covers the programs you choose, in every recording. |
| **Player** | Click a clip and it plays right there, also full screen: from 0.25x to 2x without squeaky voices, picture by picture, on repeat, and with brightness, contrast and colour of your choice. Select several to copy or delete them together. |
| **Editor** | Cut, add text, move what the studio added, set the volume of every track and clean the noise from your voice, all with the usual shortcuts. |
| **Made to share** | One button makes a clip small enough for Discord and copies it, so you only press Ctrl+V. Another one exports it vertically for TikTok and Shorts. |
| **Alerts** | Five looks and six places on the screen, with a sound when a clip is saved. Use your own sounds if you like. |
| **Games** | Clips carry the name of the game, and you can filter by it. Replay can also start by itself when you open a game and rest when you close it. |
| **Your colours** | Any colour for the program, its background, and the texts and shapes in the studio and the editor: pick it or type its number. |
| **Your graphics card** | More than one in the computer? Choose which one records. If it is gone or cannot do it, another one takes over. |
| **HDR screens** | Recorded with natural colours, as an ordinary video that looks right everywhere. |

**How light is it?** Keeping two 1440p screens with four groups of sounds and a microphone took about 1.3% of the processor and 0.5% of the graphics card's 3D part, besides its video encoder, and about 390 MB of memory (Core i5-12400, RTX 3070).

**The clip shows what is behind the game, but not the game?** The game takes the screen for itself, and then no recorder can see it from outside. Change Fullscreen to Borderless in the game's settings, or turn off "Disable fullscreen optimizations" in the properties of its `.exe`. The program tells you when this happens.

**Something went wrong?** Settings > General > Log file shows `ods.log`: what happened and when, how long every save took, and why something failed. Send it with your report. It has the names of programs and clips in it.

**Private:** no account, nothing is uploaded and nothing is put into your games. The program only asks GitHub once a day whether there is a new version, and you can turn that off.

Arabic and English. Written in Rust, with no web technology inside.

![The editor, with every sound on its own track](docs/en-editor.webp)

<div dir="rtl">

كنت طفشان وأبي برنامج خفيف وسهل الاستعمال بدون تعقيد، أحفظ فيه لقطاتي أنا وخوياي ومالي خلق أدوّر.

بنيته بـ Rust، وأساسه كامل يتمحور على الأداء. أغلب التحديثات بتكون شكلية أو أداء بحت، وبس والله.

![الصفحة الرئيسية: كل شاشة تحفظ آخر 5 دقايق](docs/ar-home.webp)

## المزايا

| المزية | وش تسوي |
|---|---|
| **آخر الدقايق** | يحفظ آخر 30 ثانية لين 10 دقايق من كل شاشة طول الوقت. صار شي حلو؟ اضغط F10 وينحفظ. |
| **كل شاشة بملف** | ولها زرها، ولين 120 إطار بالثانية. الترميز H.264 أو HEVC أو AV1، ويسويه كرت الشاشة. |
| **كل صوت بمسار** | اللعبة والمكالمة والموسيقى والمتصفح والمايك، كل واحد لحاله. وتحدد مستوى كل مجموعة بالتسجيل. |
| **الاستديو** | كاميرا، نصوص تتحرك، صور، كيبورد وماوس، كنترولر (Xbox وPlayStation)، شخصيتك الـ3D، أغنية Spotify، ونافذة برنامج أو شاشة كاملة. وتنسخ ترتيب شاشة لشاشة ثانية. تطلع بالتسجيل بس. |
| **إخفاء البرامج** | تختار برنامج، ويتغطى مكانه بكل التسجيلات. |
| **المشغّل** | اضغط المقطع ويشتغل بنفس البرنامج، وبملء الشاشة إذا تبي. وزر «تعديلات» فيه السرعة من 0.25x إلى 2x بدون ما يصير الصوت كرتوني، وصورة صورة، والتكرار، والإضاءة والتباين والألوان. وتحدد كذا مقطع وتنسخها أو تحذفها سوا. |
| **المحرر** | قص، نصوص، تحريك أشياء الاستديو، صوت كل مسار لحاله، وتنقية المايك من الإزعاج. |
| **جاهز للمشاركة** | زر يصغّر المقطع لحد ديسكورد وينسخه، وأنت تضغط Ctrl+V بس. وزر يصدّره بالطول لتيك توك وشورتس. |
| **التنبيهات** | خمس أشكال وست أماكن، ومعها صوت إذا انحفظ مقطع. وتقدر تحط أصواتك. |
| **الألعاب** | المقطع ينحفظ باسم اللعبة، وتقدر تعرض مقاطع لعبة وحدة. وتضيف ألعابك، ويشتغل الحفظ إذا فتحتها ويرتاح إذا سكرتها. |
| **ألوانك** | أي لون تبيه للبرنامج وخلفيته، وللنصوص والأشكال في الاستديو والمحرر: اختره بعينك أو اكتب رقمه. |
| **كرت الشاشة** | عندك أكثر من كرت؟ اختر اللي يصوّر. وإذا انفصل أو ما قدر، يكمل كرت ثاني بداله. |
| **شاشات HDR** | تنسجل بألوان طبيعية، فيديو عادي يطلع مضبوط بكل مكان. |

**كم ياخذ من الجهاز؟** وهو يحفظ شاشتين 1440p مع أربع مجموعات أصوات ومايك: حوالي 1.3% من المعالج، و0.5% من كرت الشاشة (3D) غير جزء ترميز الفيديو، و390 ميجا رام. القياس على Core i5-12400 وRTX 3070.

**المقطع فيه اللي ورا اللعبة، واللعبة نفسها لا؟** اللعبة ماسكة الشاشة لحالها، ووقتها ما يقدر أي برنامج يصورها من برا. حوّل Fullscreen إلى Borderless من إعدادات اللعبة، أو شيل الصح من «Disable fullscreen optimizations» في خصائص ملف اللعبة. والبرنامج ينبهك إذا صار هالشي.

**صارت مشكلة؟** الإعدادات > عام > سجل البرنامج، ويطلع لك ملف `ods.log`: وش صار ومتى، وكم أخذ كل حفظ، وليه تعطل شي. أرسله مع مشكلتك. فيه أسماء البرامج والمقاطع.

**خصوصيتك:** بدون حساب، وما يرفع شي، وما يدخل داخل الألعاب. بس يسأل GitHub مرة باليوم إذا فيه نسخة جديدة، وتقدر تطفيه.

## التثبيت

نزّل `ODSSetup.exe` من [آخر نسخة](../../releases/latest) وشغّله. ملف واحد فيه كل شي، وما يحتاج صلاحية مدير. ويندوز ممكن يحذرك لأن الملف مو موقّع: اضغط «مزيد من المعلومات» وبعدها «تشغيل على أي حال». يختار الشخص فيه مكان البرنامج ومكان المقاطع.

- يحتاج ويندوز 11 (64 بت).
- للتحديث: البرنامج يدوّر على نسخة جديدة مرة باليوم ويسألك تحدّث أو لا (تقدر تطفيه من الإعدادات > عام). الإعدادات والمقاطع تبقى.
- للإزالة: الإعدادات > التطبيقات > ODS. المقاطع تبقى.

## أزرار التسجيل

| الزر | وش يسوي |
|---|---|
| F10 | يحفظ آخر الدقايق للشاشة الأولى |
| F9 | يحفظ آخر الدقايق للشاشة الثانية |
| F8 | يحفظ آخر الدقايق لكل الشاشات |
| Ctrl+F10 | يبدأ تسجيل الشاشة الأولى ويوقفه |
| Ctrl+F9 | يبدأ تسجيل الشاشة الثانية ويوقفه |

الشاشة الثالثة F7 والرابعة F6، وكلها تتغير من الإعدادات > الأزرار.

## الأصوات

كل صوت بمسار لحاله داخل الملف: مسار فيه الكل، ومسار لكل مجموعة برامج، ومسار للمايك. من صفحة «الأصوات» تسحب أي برنامج للمجموعة اللي تبيها، وتضيف مجموعات (لين 6) وتسميها. البرامج اللي تعيد تشغيل صوت غيرها، مثل المكسرات، تنترك برا عشان ما يتكرر الصوت.

كل برنامج ينسجل بمستواه نفسه مثل ما هو عندك. وإذا تبي مجموعة أعلى أو أوطى بالمقطع، مثل Spotify وأنت مخليه واطي، حرك مستواها من نفس الصفحة، وللمايك مستوى لحاله. ما يغيّر اللي تسمعه أنت.

## الاستديو

![الاستديو: نص وشخصية وكيبورد فوق الشاشة](docs/ar-studio.webp)

لكل شاشة أشياء تطلع فوقها بالتسجيل بس: كاميرا، نص (ثابت أو متحرك)، صورة، كيبورد وماوس يبينون وش تضغط، وشخصية 3D، وأغنية Spotify، وساعة، وتغبيش، ونافذة برنامج أو شاشة كاملة. تسحبها، وتغير حجمها من الأطراف، وتلفّها، وتلزق على الحدود لحالها. وتنسخ كل ترتيب الشاشة لشاشة ثانية بزر.

- **منفصلة عن الفيديو**: إذا شغّلت هذا الخيار، تنحفظ الأشياء جنب الفيديو، وتحركها أو تحذفها بعدين من المحرر (زر E). ما تطلع للي ترسل له إلا بعد التصدير.

- **شخصيتك من ملف**: اختر «ملفك» وافتح ملف GLB أو VRM، مثل اللي يطلع من VRoid Studio أو Blender أو كيت جاهز. إذا فيها رأس تطالع الماوس، وإذا فيها فم تتكلم مع المايك، وإذا فيها حركات تختار منها. الملفات المضغوطة بـDraco ما تنفتح، صدّرها بدون ضغط.
- **أغنية Spotify**: الغلاف والاسم والوقت، بثلاث أشكال (بطاقة، شريط، غلاف). ما تحتاج تسجيل دخول، وما تطلع بالتسجيل إلا والأغنية شغالة.

ومن نفس الصفحة تخفي أي برنامج من كل التسجيلات: مكانه يتغطى بلون غامق. البرنامج نفسه ما ينلمس، فحماية الألعاب ما تتأثر.

## فوق اللعبة

خط رفيع بطرف الشاشة: المايك (يخضر إذا علا صوتك عن الحد اللي تختاره) ونقطة لكل شاشة (ملونة إذا آخر الدقايق محفوظة، حمراء إذا تسجل). ما يظهر بالفيديو، وما يبان فوق لعبة بوضع Exclusive Fullscreen.

## التنبيه

إذا انحفظ مقطع يطلع إشعار ومعه صوت. كله من الإعدادات > التنبيهات: تختار شكله (كأس، كبسولة، بطاقة، شريط، صغير) ومكانه، وتجرّبه، وتختار صوت لكل شي (انحفظ مقطع، البداية، النهاية)، وترفع أصواتك وتغير أساميها أو تحذفها. أصواتك تنحفظ في مجلد `sounds` جنب البرنامج، أول 10 ثواني من كل ملف. الصوتين «تروفي» و«هادي» مولّدين بالكود في `src/chime.rs`.

## الترميز

يدعم H.264 وHEVC وAV1، من الإعدادات > الفيديو. يطلع لك اللي يدعمه كرتك بس (AV1 يحتاج مثلًا RTX 40 وفوق).

## المحرر

![المحرر: كل صوت بمسار لحاله](docs/ar-editor.webp)

تقص، وتكتب فوق الفيديو، وتغير صوت كل مسار أو تكتمه، وتنقي المايك. الأصل ما ينلمس: التصدير يطلع لك ملف جديد. واختصاراته:

| الزر | وش يسوي |
|---|---|
| C أو S | قص عند المؤشر |
| Q / W | ابدأ هنا / وقّف هنا |
| Space أو K | تشغيل ووقوف |
| J / L | 5 ثواني ورا وقدام |
| الأسهم | حركة بسيطة، ومع Shift إطار واحد |
| Home / End | أول الفيديو وآخره |
| Delete | حذف المقطع |
| T | نص جديد |
| M | كتم كل الأصوات |
| + / - | تقريب الشريط وتبعيده |
| Ctrl+Z / Ctrl+Y | تراجع / أعد |
| V | بالطول (9:16)، أو يرجع كامل |
| Ctrl+M | تصدير |
| Ctrl+D | تصدير للديسكورد |

- **بالطول**: يطلع إطار فوق الفيديو، اسحبه للجزء اللي تبيه. يتصدّر بمقاس 1080×1920.
- **للديسكورد**: يصغّر المقطع لأقل من 20 ميجا (الحد المجاني) وينسخه. لين 5 دقايق، وكل ما كان أقصر طلع أوضح.

## اسم اللعبة

إذا كانت اللعبة مالية الشاشة وقت الحفظ، ينكتب اسمها بأول اسم الملف، وتطلع لك أزرار بصفحة «المقاطع» تعرض كل لعبة لحالها. ما تحتاج تضيفها قبل. وإذا كانت اللعبة بنافذة، أضفها من صفحة «الألعاب» عشان يعرفها. المقاطع القديمة تبقى بدون اسم.

## اللغة

عربي وإنجليزي، من الإعدادات > عام. النصوص الإنجليزية في `src/lang.rs`، وفيه فحص يوقف البناء إذا نقصت ترجمة.

## ترتيب المشروع

</div>

```
build.cmd        يفحص ويبني ويطلع ملف التثبيت
dist/            ODSSetup.exe، الملف اللي ترسله للناس
src/             البرنامج
  main.rs          الأيقونة والأزرار وربط كل شي
  config.rs        الإعدادات (ods.ini)
  lang.rs          النصوص الإنجليزية
  chime.rs         أصوات التنبيه
  games.rs         أي لعبة على أي شاشة
  autostart.rs     الفتح مع ويندوز
  update.rs        التحديث من GitHub
  record/          التصوير والصوت والحفظ
  studio/          الكاميرا والنصوص والشخصيات والأغنية وإخفاء البرامج
  ui/              النافذة وصفحاتها والرسم
  editor/          المحرر والتصدير
installer/       برنامج التثبيت والإزالة
docs/            صور هذي الصفحة
assets/          الأيقونة ومعلومات النسخة
vendor/ffmpeg/   ffmpeg اللي ينزل مع البرنامج للتصدير
examples/        أدوات لقياس الأداء والتزامن
```

<div dir="rtl">

## البناء

تحتاج Rust و Windows SDK، وملف `ffmpeg.exe` داخل `vendor\ffmpeg` (نسخة 8.1.1 full من [gyan.dev](https://www.gyan.dev/ffmpeg/builds/)). بعدها:

</div>

```
.\build.cmd
```

<div dir="rtl">

رقم النسخة في `Cargo.toml` تحت `[workspace.package]`. لنشر نسخة: ابنِها، وسوّ Release في GitHub برقمها (مثل `v1.7.0`) وارفع معه `dist\ODSSetup.exe` و`dist\RecorderSetup.exe` بنفس الاسم (نفس الملف، والثاني تدوّر عليه النسخ لين 1.8.0). البرنامج عند الناس يلقاها لحاله.

التثبيت من سطر الأوامر: `ODSSetup.exe --silent --dir D:\ODS --clips E:\REC`، ومعه `--no-desktop` إذا ما تبي أيقونة على سطح المكتب، و`--no-autostart` إذا ما تبيه يشتغل مع الجهاز.

## الرخص

البرنامج برخصة MIT، في ملف `LICENSE`.

برنامج `ffmpeg` مستقل برخصة GPL v3. رخصته ورابط الكود حقه ينزلون مع البرنامج في `ffmpeg-LICENSE.txt` و `ffmpeg-README.txt`.

</div>
