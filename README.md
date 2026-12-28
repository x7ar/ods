# ods

I was bored and wanted something light and easy, with nothing complicated about it, that saves my clips and my friends' without me having to go looking for them.

So I built it in Rust, and all of it is about performance. Most updates will be about how it looks, or purely about speed. That's it, really.

- Always keeps the last minutes of every screen; F10 / F9 saves them.
- Records every screen to its own file: H.264, HEVC or AV1, encoded by the graphics card.
- Every group of programs, and the microphone, on its own audio track.
- A simple studio per screen (camera, text, pictures, keys and mouse, 3D characters of your own from GLB or VRM files, the song Spotify plays), and programs you can hide from recordings.
- An editor with the usual shortcuts.
- Arabic and English. No web technology inside.

**[Download the latest version](../../releases/latest)**: get `RecorderSetup.exe` and run it. Needs Windows 11 (64-bit).

<div dir="rtl">

كنت طفشان وأبي برنامج خفيف وسهل الاستعمال بدون تعقيد، أحفظ فيه لقطاتي أنا وخوياي ومالي خلق أدوّر.

بنيته بـ Rust، وأساسه كامل يتمحور على الأداء. أغلب التحديثات بتكون شكلية أو أداء بحت، وبس والله.


## التثبيت

نزّل `RecorderSetup.exe` من [آخر نسخة](../../releases/latest) وشغّله. ملف واحد فيه كل شي، وما يحتاج صلاحية مدير. ويندوز ممكن يحذرك لأن الملف مو موقّع: اضغط «مزيد من المعلومات» وبعدها «تشغيل على أي حال». يختار الشخص فيه مكان البرنامج ومكان المقاطع.

- يحتاج ويندوز 11 (64 بت).
- للتحديث: البرنامج يدوّر على نسخة جديدة مرة باليوم ويسألك تحدّث أو لا (تقدر تطفيه من الإعدادات > عام). الإعدادات والمقاطع تبقى.
- للإزالة: الإعدادات > التطبيقات > المسجل. المقاطع تبقى.

| الزر | وش يسوي |
|---|---|
| F10 | يحفظ آخر الدقايق للشاشة الأولى |
| F9 | يحفظ آخر الدقايق للشاشة الثانية |
| F8 | يحفظ آخر الدقايق لكل الشاشات |
| Ctrl+F10 | يبدأ تسجيل الشاشة الأولى ويوقفه |
| Ctrl+F9 | يبدأ تسجيل الشاشة الثانية ويوقفه |

## الأصوات

كل صوت بمسار لحاله داخل الملف: مسار فيه الكل، ومسار لكل مجموعة برامج، ومسار للمايك. من صفحة «الأصوات» تسحب أي برنامج للمجموعة اللي تبيها، وتضيف مجموعات (لين 6) وتسميها. البرامج اللي تعيد تشغيل صوت غيرها، مثل المكسرات، تنترك برا عشان ما يتكرر الصوت.

## الاستديو

لكل شاشة أشياء تطلع فوقها بالتسجيل بس: كاميرا، نص (ثابت أو متحرك)، صورة، كيبورد وماوس يبينون وش تضغط، وشخصية 3D، وأغنية Spotify. تسحبها لمكانها وتغير حجمها.

- **شخصيتك من ملف**: اختر «ملفك» وافتح ملف GLB أو VRM، مثل اللي يطلع من VRoid Studio أو Blender أو كيت جاهز. إذا فيها رأس تطالع الماوس، وإذا فيها فم تتكلم مع المايك، وإذا فيها حركات تختار منها. الملفات المضغوطة بـDraco ما تنفتح، صدّرها بدون ضغط.
- **أغنية Spotify**: الغلاف والاسم والوقت، بثلاث أشكال (بطاقة، شريط، غلاف). ما تحتاج تسجيل دخول، وما تطلع بالتسجيل إلا والأغنية شغالة.

ومن نفس الصفحة تخفي أي برنامج من كل التسجيلات: مكانه يتغطى بلون غامق. البرنامج نفسه ما ينلمس، فحماية الألعاب ما تتأثر.

## فوق اللعبة

خط رفيع بطرف الشاشة: المايك (يخضر إذا علا صوتك عن الحد اللي تختاره) ونقطة لكل شاشة (ملونة إذا آخر الدقايق محفوظة، حمراء إذا تسجل). ما يظهر بالفيديو، وما يبان فوق لعبة بوضع Exclusive Fullscreen.

## التنبيه

إذا انحفظ مقطع يطلع إشعار بكاس فوق يمين الشاشة ومعه صوت. كله من الإعدادات > التنبيهات: تجرّبه، وتختار صوت لكل شي (انحفظ مقطع، البداية، النهاية)، وترفع أصواتك وتغير أساميها أو تحذفها. أصواتك تنحفظ في مجلد `sounds` جنب البرنامج، أول 10 ثواني من كل ملف. الصوتين «تروفي» و«هادي» مولّدين بالكود في `src/chime.rs`.

## الترميز

H.264 وHEVC وAV1، من الإعدادات > الفيديو. يطلع لك اللي يدعمه كرتك بس (AV1 يحتاج مثلًا RTX 40 وفوق).

## اختصارات المحرر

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
| Ctrl+M | تصدير |

## اللغة

عربي وإنجليزي، من الإعدادات > عام. النصوص الإنجليزية في `src/lang.rs`، وفيه فحص يوقف البناء إذا نقصت ترجمة.

## ترتيب المشروع

</div>

```
build.cmd        يفحص ويبني ويطلع ملف التثبيت
dist/            RecorderSetup.exe، الملف اللي ترسله للناس
src/             البرنامج
  main.rs          الأيقونة والأزرار وربط كل شي
  config.rs        الإعدادات (recorder.ini)
  lang.rs          النصوص الإنجليزية
  chime.rs         أصوات التنبيه
  autostart.rs     الفتح مع ويندوز
  update.rs        التحديث من GitHub
  record/          التصوير والصوت والحفظ
  studio/          الكاميرا والنصوص والشخصيات والأغنية وإخفاء البرامج
  ui/              النافذة وصفحاتها والرسم
  editor/          المحرر والتصدير
installer/       برنامج التثبيت والإزالة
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

رقم النسخة في `Cargo.toml` تحت `[workspace.package]`. لنشر نسخة: ابنِها، وسوّ Release في GitHub برقمها (مثل `v1.5.0`) وارفع معه `dist\RecorderSetup.exe` بنفس الاسم. البرنامج عند الناس يلقاها لحاله.

التثبيت من سطر الأوامر: `RecorderSetup.exe --silent --dir D:\Recorder --clips E:\REC`، ومعه `--no-desktop` إذا ما تبي أيقونة على سطح المكتب، و`--no-autostart` إذا ما تبيه يشتغل مع الجهاز.

## الرخص

البرنامج برخصة MIT، في ملف `LICENSE`.

`ffmpeg` برنامج مستقل برخصة GPL v3. رخصته ورابط الكود حقه ينزلون مع البرنامج في `ffmpeg-LICENSE.txt` و `ffmpeg-README.txt`.

</div>
