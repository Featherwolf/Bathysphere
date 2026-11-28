// SPDX-License-Identifier: GPL-2.0-or-later
// Generated from regex-syntax 0.8.12 (the version Cargo.lock pins for bathys-proto's regex crate):
// src/unicode_tables/property_names.rs, property_values.rs and the BY_NAME lists of the class tables
// (Unicode 16.0.0); costs measured against bathys-proto compiled to wasm (the smallest n where
// ^(?:\p{X}){n}$ exceeds the 1 MiB limit, for \p and \P of every class). Do not edit by hand:
// test/spec-tables.test.ts checks the name tables against the crate sources when the cargo registry
// has them, and the wasm differentials in test/instructions.test.ts and test/audit-v11.test.ts cover
// the costs.
//
// What \p{…} / \P{…} names regex-syntax accepts (src/unicode.rs ClassQuery::canonicalize), and an
// estimate of what one such class costs in the compiled regex (for the 1 MiB size limit).

export const REGEX_SYNTAX_VERSION = "0.8.12";

const PROPERTY_NAMES_SRC =
  "age=Age ahex=ASCII_Hex_Digit alpha=Alphabetic alphabetic=Alphabetic asciihexdigit=ASCII_Hex_Digit " +
  "bc=Bidi_Class bidic=Bidi_Control bidiclass=Bidi_Class bidicontrol=Bidi_Control bidim=Bidi_Mirrored " +
  "bidimirrored=Bidi_Mirrored bidimirroringglyph=Bidi_Mirroring_Glyph bidipairedbracket=Bidi_Paired_Bracket " +
  "bidipairedbrackettype=Bidi_Paired_Bracket_Type blk=Block block=Block bmg=Bidi_Mirroring_Glyph " +
  "bpb=Bidi_Paired_Bracket bpt=Bidi_Paired_Bracket_Type canonicalcombiningclass=Canonical_Combining_Class " +
  "cased=Cased casefolding=Case_Folding caseignorable=Case_Ignorable ccc=Canonical_Combining_Class " +
  "ce=Composition_Exclusion cf=Case_Folding changeswhencasefolded=Changes_When_Casefolded " +
  "changeswhencasemapped=Changes_When_Casemapped changeswhenlowercased=Changes_When_Lowercased " +
  "changeswhennfkccasefolded=Changes_When_NFKC_Casefolded changeswhentitlecased=Changes_When_Titlecased " +
  "changeswhenuppercased=Changes_When_Uppercased ci=Case_Ignorable cjkaccountingnumeric=kAccountingNumeric " +
  "cjkcompatibilityvariant=kCompatibilityVariant cjkiicore=kIICore cjkirggsource=kIRG_GSource " +
  "cjkirghsource=kIRG_HSource cjkirgjsource=kIRG_JSource cjkirgkpsource=kIRG_KPSource cjkirgksource=kIRG_KSource " +
  "cjkirgmsource=kIRG_MSource cjkirgssource=kIRG_SSource cjkirgtsource=kIRG_TSource cjkirguksource=kIRG_UKSource " +
  "cjkirgusource=kIRG_USource cjkirgvsource=kIRG_VSource cjkothernumeric=kOtherNumeric " +
  "cjkprimarynumeric=kPrimaryNumeric cjkrsunicode=kRSUnicode compex=Full_Composition_Exclusion " +
  "compositionexclusion=Composition_Exclusion cwcf=Changes_When_Casefolded cwcm=Changes_When_Casemapped " +
  "cwkcf=Changes_When_NFKC_Casefolded cwl=Changes_When_Lowercased cwt=Changes_When_Titlecased " +
  "cwu=Changes_When_Uppercased dash=Dash decompositionmapping=Decomposition_Mapping " +
  "decompositiontype=Decomposition_Type defaultignorablecodepoint=Default_Ignorable_Code_Point dep=Deprecated " +
  "deprecated=Deprecated di=Default_Ignorable_Code_Point dia=Diacritic diacritic=Diacritic " +
  "dm=Decomposition_Mapping dt=Decomposition_Type ea=East_Asian_Width eastasianwidth=East_Asian_Width " +
  "ebase=Emoji_Modifier_Base ecomp=Emoji_Component emod=Emoji_Modifier emoji=Emoji emojicomponent=Emoji_Component " +
  "emojimodifier=Emoji_Modifier emojimodifierbase=Emoji_Modifier_Base emojipresentation=Emoji_Presentation " +
  "epres=Emoji_Presentation equideo=Equivalent_Unified_Ideograph " +
  "equivalentunifiedideograph=Equivalent_Unified_Ideograph expandsonnfc=Expands_On_NFC " +
  "expandsonnfd=Expands_On_NFD expandsonnfkc=Expands_On_NFKC expandsonnfkd=Expands_On_NFKD ext=Extender " +
  "extendedpictographic=Extended_Pictographic extender=Extender extpict=Extended_Pictographic " +
  "fcnfkc=FC_NFKC_Closure fcnfkcclosure=FC_NFKC_Closure fullcompositionexclusion=Full_Composition_Exclusion " +
  "gc=General_Category gcb=Grapheme_Cluster_Break generalcategory=General_Category graphemebase=Grapheme_Base " +
  "graphemeclusterbreak=Grapheme_Cluster_Break graphemeextend=Grapheme_Extend graphemelink=Grapheme_Link " +
  "grbase=Grapheme_Base grext=Grapheme_Extend grlink=Grapheme_Link hangulsyllabletype=Hangul_Syllable_Type " +
  "hex=Hex_Digit hexdigit=Hex_Digit hst=Hangul_Syllable_Type hyphen=Hyphen idc=ID_Continue " +
  "idcompatmathcontinue=ID_Compat_Math_Continue idcompatmathstart=ID_Compat_Math_Start idcontinue=ID_Continue " +
  "ideo=Ideographic ideographic=Ideographic ids=ID_Start idsb=IDS_Binary_Operator " +
  "idsbinaryoperator=IDS_Binary_Operator idst=IDS_Trinary_Operator idstart=ID_Start " +
  "idstrinaryoperator=IDS_Trinary_Operator idsu=IDS_Unary_Operator idsunaryoperator=IDS_Unary_Operator " +
  "incb=Indic_Conjunct_Break indicconjunctbreak=Indic_Conjunct_Break " +
  "indicpositionalcategory=Indic_Positional_Category indicsyllabiccategory=Indic_Syllabic_Category " +
  "inpc=Indic_Positional_Category insc=Indic_Syllabic_Category isc=ISO_Comment jamoshortname=Jamo_Short_Name " +
  "jg=Joining_Group joinc=Join_Control joincontrol=Join_Control joininggroup=Joining_Group " +
  "joiningtype=Joining_Type jsn=Jamo_Short_Name jt=Joining_Type kaccountingnumeric=kAccountingNumeric " +
  "kcompatibilityvariant=kCompatibilityVariant kehcat=kEH_Cat kehdesc=kEH_Desc kehhg=kEH_HG kehifao=kEH_IFAO " +
  "kehjsesh=kEH_JSesh kehnomirror=kEH_NoMirror kehnorotate=kEH_NoRotate kiicore=kIICore kirggsource=kIRG_GSource " +
  "kirghsource=kIRG_HSource kirgjsource=kIRG_JSource kirgkpsource=kIRG_KPSource kirgksource=kIRG_KSource " +
  "kirgmsource=kIRG_MSource kirgssource=kIRG_SSource kirgtsource=kIRG_TSource kirguksource=kIRG_UKSource " +
  "kirgusource=kIRG_USource kirgvsource=kIRG_VSource kothernumeric=kOtherNumeric kprimarynumeric=kPrimaryNumeric " +
  "krsunicode=kRSUnicode lb=Line_Break lc=Lowercase_Mapping linebreak=Line_Break loe=Logical_Order_Exception " +
  "logicalorderexception=Logical_Order_Exception lower=Lowercase lowercase=Lowercase " +
  "lowercasemapping=Lowercase_Mapping math=Math mcm=Modifier_Combining_Mark " +
  "modifiercombiningmark=Modifier_Combining_Mark na=Name na1=Unicode_1_Name name=Name namealias=Name_Alias " +
  "nchar=Noncharacter_Code_Point nfcqc=NFC_Quick_Check nfcquickcheck=NFC_Quick_Check nfdqc=NFD_Quick_Check " +
  "nfdquickcheck=NFD_Quick_Check nfkccasefold=NFKC_Casefold nfkccf=NFKC_Casefold nfkcqc=NFKC_Quick_Check " +
  "nfkcquickcheck=NFKC_Quick_Check nfkcscf=NFKC_Simple_Casefold nfkcsimplecasefold=NFKC_Simple_Casefold " +
  "nfkdqc=NFKD_Quick_Check nfkdquickcheck=NFKD_Quick_Check noncharactercodepoint=Noncharacter_Code_Point " +
  "nt=Numeric_Type numerictype=Numeric_Type numericvalue=Numeric_Value nv=Numeric_Value oalpha=Other_Alphabetic " +
  "ocomment=ISO_Comment odi=Other_Default_Ignorable_Code_Point ogrext=Other_Grapheme_Extend " +
  "oidc=Other_ID_Continue oids=Other_ID_Start olower=Other_Lowercase omath=Other_Math " +
  "otheralphabetic=Other_Alphabetic otherdefaultignorablecodepoint=Other_Default_Ignorable_Code_Point " +
  "othergraphemeextend=Other_Grapheme_Extend otheridcontinue=Other_ID_Continue otheridstart=Other_ID_Start " +
  "otherlowercase=Other_Lowercase othermath=Other_Math otheruppercase=Other_Uppercase oupper=Other_Uppercase " +
  "patsyn=Pattern_Syntax patternsyntax=Pattern_Syntax patternwhitespace=Pattern_White_Space " +
  "patws=Pattern_White_Space pcm=Prepended_Concatenation_Mark " +
  "prependedconcatenationmark=Prepended_Concatenation_Mark qmark=Quotation_Mark quotationmark=Quotation_Mark " +
  "radical=Radical regionalindicator=Regional_Indicator ri=Regional_Indicator sb=Sentence_Break sc=Script " +
  "scf=Simple_Case_Folding script=Script scriptextensions=Script_Extensions scx=Script_Extensions sd=Soft_Dotted " +
  "sentencebreak=Sentence_Break sentenceterminal=Sentence_Terminal sfc=Simple_Case_Folding " +
  "simplecasefolding=Simple_Case_Folding simplelowercasemapping=Simple_Lowercase_Mapping " +
  "simpletitlecasemapping=Simple_Titlecase_Mapping simpleuppercasemapping=Simple_Uppercase_Mapping " +
  "slc=Simple_Lowercase_Mapping softdotted=Soft_Dotted space=White_Space stc=Simple_Titlecase_Mapping " +
  "sterm=Sentence_Terminal suc=Simple_Uppercase_Mapping tc=Titlecase_Mapping term=Terminal_Punctuation " +
  "terminalpunctuation=Terminal_Punctuation titlecasemapping=Titlecase_Mapping uc=Uppercase_Mapping " +
  "uideo=Unified_Ideograph unicode1name=Unicode_1_Name unicoderadicalstroke=kRSUnicode " +
  "unifiedideograph=Unified_Ideograph upper=Uppercase uppercase=Uppercase uppercasemapping=Uppercase_Mapping " +
  "urs=kRSUnicode variationselector=Variation_Selector verticalorientation=Vertical_Orientation " +
  "vo=Vertical_Orientation vs=Variation_Selector wb=Word_Break whitespace=White_Space wordbreak=Word_Break " +
  "wspace=White_Space xidc=XID_Continue xidcontinue=XID_Continue xids=XID_Start xidstart=XID_Start " +
  "xonfc=Expands_On_NFC xonfd=Expands_On_NFD xonfkc=Expands_On_NFKC xonfkd=Expands_On_NFKD";
const VALUES_AGE_SRC =
  "1.1=V1_1 10.0=V10_0 11.0=V11_0 12.0=V12_0 12.1=V12_1 13.0=V13_0 14.0=V14_0 15.0=V15_0 15.1=V15_1 16.0=V16_0 " +
  "2.0=V2_0 2.1=V2_1 3.0=V3_0 3.1=V3_1 3.2=V3_2 4.0=V4_0 4.1=V4_1 5.0=V5_0 5.1=V5_1 5.2=V5_2 6.0=V6_0 6.1=V6_1 " +
  "6.2=V6_2 6.3=V6_3 7.0=V7_0 8.0=V8_0 9.0=V9_0 na=Unassigned unassigned=Unassigned v100=V10_0 v11=V1_1 " +
  "v110=V11_0 v120=V12_0 v121=V12_1 v130=V13_0 v140=V14_0 v150=V15_0 v151=V15_1 v160=V16_0 v20=V2_0 v21=V2_1 " +
  "v30=V3_0 v31=V3_1 v32=V3_2 v40=V4_0 v41=V4_1 v50=V5_0 v51=V5_1 v52=V5_2 v60=V6_0 v61=V6_1 v62=V6_2 v63=V6_3 " +
  "v70=V7_0 v80=V8_0 v90=V9_0";
const VALUES_GENERAL_CATEGORY_SRC =
  "c=Other casedletter=Cased_Letter cc=Control cf=Format closepunctuation=Close_Punctuation cn=Unassigned " +
  "cntrl=Control co=Private_Use combiningmark=Mark connectorpunctuation=Connector_Punctuation control=Control " +
  "cs=Surrogate currencysymbol=Currency_Symbol dashpunctuation=Dash_Punctuation decimalnumber=Decimal_Number " +
  "digit=Decimal_Number enclosingmark=Enclosing_Mark finalpunctuation=Final_Punctuation format=Format " +
  "initialpunctuation=Initial_Punctuation l=Letter lc=Cased_Letter letter=Letter letternumber=Letter_Number " +
  "lineseparator=Line_Separator ll=Lowercase_Letter lm=Modifier_Letter lo=Other_Letter " +
  "lowercaseletter=Lowercase_Letter lt=Titlecase_Letter lu=Uppercase_Letter m=Mark mark=Mark " +
  "mathsymbol=Math_Symbol mc=Spacing_Mark me=Enclosing_Mark mn=Nonspacing_Mark modifierletter=Modifier_Letter " +
  "modifiersymbol=Modifier_Symbol n=Number nd=Decimal_Number nl=Letter_Number no=Other_Number " +
  "nonspacingmark=Nonspacing_Mark number=Number openpunctuation=Open_Punctuation other=Other " +
  "otherletter=Other_Letter othernumber=Other_Number otherpunctuation=Other_Punctuation othersymbol=Other_Symbol " +
  "p=Punctuation paragraphseparator=Paragraph_Separator pc=Connector_Punctuation pd=Dash_Punctuation " +
  "pe=Close_Punctuation pf=Final_Punctuation pi=Initial_Punctuation po=Other_Punctuation privateuse=Private_Use " +
  "ps=Open_Punctuation punct=Punctuation punctuation=Punctuation s=Symbol sc=Currency_Symbol separator=Separator " +
  "sk=Modifier_Symbol sm=Math_Symbol so=Other_Symbol spaceseparator=Space_Separator spacingmark=Spacing_Mark " +
  "surrogate=Surrogate symbol=Symbol titlecaseletter=Titlecase_Letter unassigned=Unassigned " +
  "uppercaseletter=Uppercase_Letter z=Separator zl=Line_Separator zp=Paragraph_Separator zs=Space_Separator";
const VALUES_GRAPHEME_CLUSTER_BREAK_SRC =
  "cn=Control control=Control cr=CR eb=E_Base ebase=E_Base ebasegaz=E_Base_GAZ ebg=E_Base_GAZ em=E_Modifier " +
  "emodifier=E_Modifier ex=Extend extend=Extend gaz=Glue_After_Zwj glueafterzwj=Glue_After_Zwj l=L lf=LF lv=LV " +
  "lvt=LVT other=Other pp=Prepend prepend=Prepend regionalindicator=Regional_Indicator ri=Regional_Indicator " +
  "sm=SpacingMark spacingmark=SpacingMark t=T v=V xx=Other zwj=ZWJ";
const VALUES_SCRIPT_SRC =
  "adlam=Adlam adlm=Adlam aghb=Caucasian_Albanian ahom=Ahom anatolianhieroglyphs=Anatolian_Hieroglyphs " +
  "arab=Arabic arabic=Arabic armenian=Armenian armi=Imperial_Aramaic armn=Armenian avestan=Avestan avst=Avestan " +
  "bali=Balinese balinese=Balinese bamu=Bamum bamum=Bamum bass=Bassa_Vah bassavah=Bassa_Vah batak=Batak " +
  "batk=Batak beng=Bengali bengali=Bengali bhaiksuki=Bhaiksuki bhks=Bhaiksuki bopo=Bopomofo bopomofo=Bopomofo " +
  "brah=Brahmi brahmi=Brahmi brai=Braille braille=Braille bugi=Buginese buginese=Buginese buhd=Buhid buhid=Buhid " +
  "cakm=Chakma canadianaboriginal=Canadian_Aboriginal cans=Canadian_Aboriginal cari=Carian carian=Carian " +
  "caucasianalbanian=Caucasian_Albanian chakma=Chakma cham=Cham cher=Cherokee cherokee=Cherokee " +
  "chorasmian=Chorasmian chrs=Chorasmian common=Common copt=Coptic coptic=Coptic cpmn=Cypro_Minoan cprt=Cypriot " +
  "cuneiform=Cuneiform cypriot=Cypriot cyprominoan=Cypro_Minoan cyrillic=Cyrillic cyrl=Cyrillic deseret=Deseret " +
  "deva=Devanagari devanagari=Devanagari diak=Dives_Akuru divesakuru=Dives_Akuru dogr=Dogra dogra=Dogra " +
  "dsrt=Deseret dupl=Duployan duployan=Duployan egyp=Egyptian_Hieroglyphs " +
  "egyptianhieroglyphs=Egyptian_Hieroglyphs elba=Elbasan elbasan=Elbasan elym=Elymaic elymaic=Elymaic " +
  "ethi=Ethiopic ethiopic=Ethiopic gara=Garay garay=Garay geor=Georgian georgian=Georgian glag=Glagolitic " +
  "glagolitic=Glagolitic gong=Gunjala_Gondi gonm=Masaram_Gondi goth=Gothic gothic=Gothic gran=Grantha " +
  "grantha=Grantha greek=Greek grek=Greek gujarati=Gujarati gujr=Gujarati gukh=Gurung_Khema " +
  "gunjalagondi=Gunjala_Gondi gurmukhi=Gurmukhi guru=Gurmukhi gurungkhema=Gurung_Khema han=Han hang=Hangul " +
  "hangul=Hangul hani=Han hanifirohingya=Hanifi_Rohingya hano=Hanunoo hanunoo=Hanunoo hatr=Hatran hatran=Hatran " +
  "hebr=Hebrew hebrew=Hebrew hira=Hiragana hiragana=Hiragana hluw=Anatolian_Hieroglyphs hmng=Pahawh_Hmong " +
  "hmnp=Nyiakeng_Puachue_Hmong hrkt=Katakana_Or_Hiragana hung=Old_Hungarian imperialaramaic=Imperial_Aramaic " +
  "inherited=Inherited inscriptionalpahlavi=Inscriptional_Pahlavi inscriptionalparthian=Inscriptional_Parthian " +
  "ital=Old_Italic java=Javanese javanese=Javanese kaithi=Kaithi kali=Kayah_Li kana=Katakana kannada=Kannada " +
  "katakana=Katakana katakanaorhiragana=Katakana_Or_Hiragana kawi=Kawi kayahli=Kayah_Li khar=Kharoshthi " +
  "kharoshthi=Kharoshthi khitansmallscript=Khitan_Small_Script khmer=Khmer khmr=Khmer khoj=Khojki khojki=Khojki " +
  "khudawadi=Khudawadi kiratrai=Kirat_Rai kits=Khitan_Small_Script knda=Kannada krai=Kirat_Rai kthi=Kaithi " +
  "lana=Tai_Tham lao=Lao laoo=Lao latin=Latin latn=Latin lepc=Lepcha lepcha=Lepcha limb=Limbu limbu=Limbu " +
  "lina=Linear_A linb=Linear_B lineara=Linear_A linearb=Linear_B lisu=Lisu lyci=Lycian lycian=Lycian lydi=Lydian " +
  "lydian=Lydian mahajani=Mahajani mahj=Mahajani maka=Makasar makasar=Makasar malayalam=Malayalam mand=Mandaic " +
  "mandaic=Mandaic mani=Manichaean manichaean=Manichaean marc=Marchen marchen=Marchen masaramgondi=Masaram_Gondi " +
  "medefaidrin=Medefaidrin medf=Medefaidrin meeteimayek=Meetei_Mayek mend=Mende_Kikakui " +
  "mendekikakui=Mende_Kikakui merc=Meroitic_Cursive mero=Meroitic_Hieroglyphs meroiticcursive=Meroitic_Cursive " +
  "meroitichieroglyphs=Meroitic_Hieroglyphs miao=Miao mlym=Malayalam modi=Modi mong=Mongolian mongolian=Mongolian " +
  "mro=Mro mroo=Mro mtei=Meetei_Mayek mult=Multani multani=Multani myanmar=Myanmar mymr=Myanmar " +
  "nabataean=Nabataean nagm=Nag_Mundari nagmundari=Nag_Mundari nand=Nandinagari nandinagari=Nandinagari " +
  "narb=Old_North_Arabian nbat=Nabataean newa=Newa newtailue=New_Tai_Lue nko=Nko nkoo=Nko nshu=Nushu nushu=Nushu " +
  "nyiakengpuachuehmong=Nyiakeng_Puachue_Hmong ogam=Ogham ogham=Ogham olchiki=Ol_Chiki olck=Ol_Chiki " +
  "oldhungarian=Old_Hungarian olditalic=Old_Italic oldnortharabian=Old_North_Arabian oldpermic=Old_Permic " +
  "oldpersian=Old_Persian oldsogdian=Old_Sogdian oldsoutharabian=Old_South_Arabian oldturkic=Old_Turkic " +
  "olduyghur=Old_Uyghur olonal=Ol_Onal onao=Ol_Onal oriya=Oriya orkh=Old_Turkic orya=Oriya osage=Osage osge=Osage " +
  "osma=Osmanya osmanya=Osmanya ougr=Old_Uyghur pahawhhmong=Pahawh_Hmong palm=Palmyrene palmyrene=Palmyrene " +
  "pauc=Pau_Cin_Hau paucinhau=Pau_Cin_Hau perm=Old_Permic phag=Phags_Pa phagspa=Phags_Pa " +
  "phli=Inscriptional_Pahlavi phlp=Psalter_Pahlavi phnx=Phoenician phoenician=Phoenician plrd=Miao " +
  "prti=Inscriptional_Parthian psalterpahlavi=Psalter_Pahlavi qaac=Coptic qaai=Inherited rejang=Rejang " +
  "rjng=Rejang rohg=Hanifi_Rohingya runic=Runic runr=Runic samaritan=Samaritan samr=Samaritan " +
  "sarb=Old_South_Arabian saur=Saurashtra saurashtra=Saurashtra sgnw=SignWriting sharada=Sharada shavian=Shavian " +
  "shaw=Shavian shrd=Sharada sidd=Siddham siddham=Siddham signwriting=SignWriting sind=Khudawadi sinh=Sinhala " +
  "sinhala=Sinhala sogd=Sogdian sogdian=Sogdian sogo=Old_Sogdian sora=Sora_Sompeng sorasompeng=Sora_Sompeng " +
  "soyo=Soyombo soyombo=Soyombo sund=Sundanese sundanese=Sundanese sunu=Sunuwar sunuwar=Sunuwar sylo=Syloti_Nagri " +
  "sylotinagri=Syloti_Nagri syrc=Syriac syriac=Syriac tagalog=Tagalog tagb=Tagbanwa tagbanwa=Tagbanwa " +
  "taile=Tai_Le taitham=Tai_Tham taiviet=Tai_Viet takr=Takri takri=Takri tale=Tai_Le talu=New_Tai_Lue tamil=Tamil " +
  "taml=Tamil tang=Tangut tangsa=Tangsa tangut=Tangut tavt=Tai_Viet telu=Telugu telugu=Telugu tfng=Tifinagh " +
  "tglg=Tagalog thaa=Thaana thaana=Thaana thai=Thai tibetan=Tibetan tibt=Tibetan tifinagh=Tifinagh tirh=Tirhuta " +
  "tirhuta=Tirhuta tnsa=Tangsa todhri=Todhri todr=Todhri toto=Toto tulutigalari=Tulu_Tigalari tutg=Tulu_Tigalari " +
  "ugar=Ugaritic ugaritic=Ugaritic unknown=Unknown vai=Vai vaii=Vai vith=Vithkuqi vithkuqi=Vithkuqi wancho=Wancho " +
  "wara=Warang_Citi warangciti=Warang_Citi wcho=Wancho xpeo=Old_Persian xsux=Cuneiform yezi=Yezidi yezidi=Yezidi " +
  "yi=Yi yiii=Yi zanabazarsquare=Zanabazar_Square zanb=Zanabazar_Square zinh=Inherited zyyy=Common zzzz=Unknown";
const VALUES_SCRIPT_EXTENSIONS_SRC =
  "adlam=Adlam adlm=Adlam aghb=Caucasian_Albanian ahom=Ahom anatolianhieroglyphs=Anatolian_Hieroglyphs " +
  "arab=Arabic arabic=Arabic armenian=Armenian armi=Imperial_Aramaic armn=Armenian avestan=Avestan avst=Avestan " +
  "bali=Balinese balinese=Balinese bamu=Bamum bamum=Bamum bass=Bassa_Vah bassavah=Bassa_Vah batak=Batak " +
  "batk=Batak beng=Bengali bengali=Bengali bhaiksuki=Bhaiksuki bhks=Bhaiksuki bopo=Bopomofo bopomofo=Bopomofo " +
  "brah=Brahmi brahmi=Brahmi brai=Braille braille=Braille bugi=Buginese buginese=Buginese buhd=Buhid buhid=Buhid " +
  "cakm=Chakma canadianaboriginal=Canadian_Aboriginal cans=Canadian_Aboriginal cari=Carian carian=Carian " +
  "caucasianalbanian=Caucasian_Albanian chakma=Chakma cham=Cham cher=Cherokee cherokee=Cherokee " +
  "chorasmian=Chorasmian chrs=Chorasmian common=Common copt=Coptic coptic=Coptic cpmn=Cypro_Minoan cprt=Cypriot " +
  "cuneiform=Cuneiform cypriot=Cypriot cyprominoan=Cypro_Minoan cyrillic=Cyrillic cyrl=Cyrillic deseret=Deseret " +
  "deva=Devanagari devanagari=Devanagari diak=Dives_Akuru divesakuru=Dives_Akuru dogr=Dogra dogra=Dogra " +
  "dsrt=Deseret dupl=Duployan duployan=Duployan egyp=Egyptian_Hieroglyphs " +
  "egyptianhieroglyphs=Egyptian_Hieroglyphs elba=Elbasan elbasan=Elbasan elym=Elymaic elymaic=Elymaic " +
  "ethi=Ethiopic ethiopic=Ethiopic gara=Garay garay=Garay geor=Georgian georgian=Georgian glag=Glagolitic " +
  "glagolitic=Glagolitic gong=Gunjala_Gondi gonm=Masaram_Gondi goth=Gothic gothic=Gothic gran=Grantha " +
  "grantha=Grantha greek=Greek grek=Greek gujarati=Gujarati gujr=Gujarati gukh=Gurung_Khema " +
  "gunjalagondi=Gunjala_Gondi gurmukhi=Gurmukhi guru=Gurmukhi gurungkhema=Gurung_Khema han=Han hang=Hangul " +
  "hangul=Hangul hani=Han hanifirohingya=Hanifi_Rohingya hano=Hanunoo hanunoo=Hanunoo hatr=Hatran hatran=Hatran " +
  "hebr=Hebrew hebrew=Hebrew hira=Hiragana hiragana=Hiragana hluw=Anatolian_Hieroglyphs hmng=Pahawh_Hmong " +
  "hmnp=Nyiakeng_Puachue_Hmong hrkt=Katakana_Or_Hiragana hung=Old_Hungarian imperialaramaic=Imperial_Aramaic " +
  "inherited=Inherited inscriptionalpahlavi=Inscriptional_Pahlavi inscriptionalparthian=Inscriptional_Parthian " +
  "ital=Old_Italic java=Javanese javanese=Javanese kaithi=Kaithi kali=Kayah_Li kana=Katakana kannada=Kannada " +
  "katakana=Katakana katakanaorhiragana=Katakana_Or_Hiragana kawi=Kawi kayahli=Kayah_Li khar=Kharoshthi " +
  "kharoshthi=Kharoshthi khitansmallscript=Khitan_Small_Script khmer=Khmer khmr=Khmer khoj=Khojki khojki=Khojki " +
  "khudawadi=Khudawadi kiratrai=Kirat_Rai kits=Khitan_Small_Script knda=Kannada krai=Kirat_Rai kthi=Kaithi " +
  "lana=Tai_Tham lao=Lao laoo=Lao latin=Latin latn=Latin lepc=Lepcha lepcha=Lepcha limb=Limbu limbu=Limbu " +
  "lina=Linear_A linb=Linear_B lineara=Linear_A linearb=Linear_B lisu=Lisu lyci=Lycian lycian=Lycian lydi=Lydian " +
  "lydian=Lydian mahajani=Mahajani mahj=Mahajani maka=Makasar makasar=Makasar malayalam=Malayalam mand=Mandaic " +
  "mandaic=Mandaic mani=Manichaean manichaean=Manichaean marc=Marchen marchen=Marchen masaramgondi=Masaram_Gondi " +
  "medefaidrin=Medefaidrin medf=Medefaidrin meeteimayek=Meetei_Mayek mend=Mende_Kikakui " +
  "mendekikakui=Mende_Kikakui merc=Meroitic_Cursive mero=Meroitic_Hieroglyphs meroiticcursive=Meroitic_Cursive " +
  "meroitichieroglyphs=Meroitic_Hieroglyphs miao=Miao mlym=Malayalam modi=Modi mong=Mongolian mongolian=Mongolian " +
  "mro=Mro mroo=Mro mtei=Meetei_Mayek mult=Multani multani=Multani myanmar=Myanmar mymr=Myanmar " +
  "nabataean=Nabataean nagm=Nag_Mundari nagmundari=Nag_Mundari nand=Nandinagari nandinagari=Nandinagari " +
  "narb=Old_North_Arabian nbat=Nabataean newa=Newa newtailue=New_Tai_Lue nko=Nko nkoo=Nko nshu=Nushu nushu=Nushu " +
  "nyiakengpuachuehmong=Nyiakeng_Puachue_Hmong ogam=Ogham ogham=Ogham olchiki=Ol_Chiki olck=Ol_Chiki " +
  "oldhungarian=Old_Hungarian olditalic=Old_Italic oldnortharabian=Old_North_Arabian oldpermic=Old_Permic " +
  "oldpersian=Old_Persian oldsogdian=Old_Sogdian oldsoutharabian=Old_South_Arabian oldturkic=Old_Turkic " +
  "olduyghur=Old_Uyghur olonal=Ol_Onal onao=Ol_Onal oriya=Oriya orkh=Old_Turkic orya=Oriya osage=Osage osge=Osage " +
  "osma=Osmanya osmanya=Osmanya ougr=Old_Uyghur pahawhhmong=Pahawh_Hmong palm=Palmyrene palmyrene=Palmyrene " +
  "pauc=Pau_Cin_Hau paucinhau=Pau_Cin_Hau perm=Old_Permic phag=Phags_Pa phagspa=Phags_Pa " +
  "phli=Inscriptional_Pahlavi phlp=Psalter_Pahlavi phnx=Phoenician phoenician=Phoenician plrd=Miao " +
  "prti=Inscriptional_Parthian psalterpahlavi=Psalter_Pahlavi qaac=Coptic qaai=Inherited rejang=Rejang " +
  "rjng=Rejang rohg=Hanifi_Rohingya runic=Runic runr=Runic samaritan=Samaritan samr=Samaritan " +
  "sarb=Old_South_Arabian saur=Saurashtra saurashtra=Saurashtra sgnw=SignWriting sharada=Sharada shavian=Shavian " +
  "shaw=Shavian shrd=Sharada sidd=Siddham siddham=Siddham signwriting=SignWriting sind=Khudawadi sinh=Sinhala " +
  "sinhala=Sinhala sogd=Sogdian sogdian=Sogdian sogo=Old_Sogdian sora=Sora_Sompeng sorasompeng=Sora_Sompeng " +
  "soyo=Soyombo soyombo=Soyombo sund=Sundanese sundanese=Sundanese sunu=Sunuwar sunuwar=Sunuwar sylo=Syloti_Nagri " +
  "sylotinagri=Syloti_Nagri syrc=Syriac syriac=Syriac tagalog=Tagalog tagb=Tagbanwa tagbanwa=Tagbanwa " +
  "taile=Tai_Le taitham=Tai_Tham taiviet=Tai_Viet takr=Takri takri=Takri tale=Tai_Le talu=New_Tai_Lue tamil=Tamil " +
  "taml=Tamil tang=Tangut tangsa=Tangsa tangut=Tangut tavt=Tai_Viet telu=Telugu telugu=Telugu tfng=Tifinagh " +
  "tglg=Tagalog thaa=Thaana thaana=Thaana thai=Thai tibetan=Tibetan tibt=Tibetan tifinagh=Tifinagh tirh=Tirhuta " +
  "tirhuta=Tirhuta tnsa=Tangsa todhri=Todhri todr=Todhri toto=Toto tulutigalari=Tulu_Tigalari tutg=Tulu_Tigalari " +
  "ugar=Ugaritic ugaritic=Ugaritic unknown=Unknown vai=Vai vaii=Vai vith=Vithkuqi vithkuqi=Vithkuqi wancho=Wancho " +
  "wara=Warang_Citi warangciti=Warang_Citi wcho=Wancho xpeo=Old_Persian xsux=Cuneiform yezi=Yezidi yezidi=Yezidi " +
  "yi=Yi yiii=Yi zanabazarsquare=Zanabazar_Square zanb=Zanabazar_Square zinh=Inherited zyyy=Common zzzz=Unknown";
const VALUES_SENTENCE_BREAK_SRC =
  "at=ATerm aterm=ATerm cl=Close close=Close cr=CR ex=Extend extend=Extend fo=Format format=Format le=OLetter " +
  "lf=LF lo=Lower lower=Lower nu=Numeric numeric=Numeric oletter=OLetter other=Other sc=SContinue " +
  "scontinue=SContinue se=Sep sep=Sep sp=Sp st=STerm sterm=STerm up=Upper upper=Upper xx=Other";
const VALUES_WORD_BREAK_SRC =
  "aletter=ALetter cr=CR doublequote=Double_Quote dq=Double_Quote eb=E_Base ebase=E_Base ebasegaz=E_Base_GAZ " +
  "ebg=E_Base_GAZ em=E_Modifier emodifier=E_Modifier ex=ExtendNumLet extend=Extend extendnumlet=ExtendNumLet " +
  "fo=Format format=Format gaz=Glue_After_Zwj glueafterzwj=Glue_After_Zwj hebrewletter=Hebrew_Letter " +
  "hl=Hebrew_Letter ka=Katakana katakana=Katakana le=ALetter lf=LF mb=MidNumLet midletter=MidLetter midnum=MidNum " +
  "midnumlet=MidNumLet ml=MidLetter mn=MidNum newline=Newline nl=Newline nu=Numeric numeric=Numeric other=Other " +
  "regionalindicator=Regional_Indicator ri=Regional_Indicator singlequote=Single_Quote sq=Single_Quote " +
  "wsegspace=WSegSpace xx=Other zwj=ZWJ";
const CLASSES_BOOL_SRC =
  "ASCII_Hex_Digit Alphabetic Bidi_Control Bidi_Mirrored Case_Ignorable Cased Changes_When_Casefolded " +
  "Changes_When_Casemapped Changes_When_Lowercased Changes_When_Titlecased Changes_When_Uppercased Dash " +
  "Default_Ignorable_Code_Point Deprecated Diacritic Emoji Emoji_Component Emoji_Modifier Emoji_Modifier_Base " +
  "Emoji_Presentation Extended_Pictographic Extender Grapheme_Base Grapheme_Extend Grapheme_Link Hex_Digit Hyphen " +
  "IDS_Binary_Operator IDS_Trinary_Operator IDS_Unary_Operator ID_Compat_Math_Continue ID_Compat_Math_Start " +
  "ID_Continue ID_Start Ideographic InCB Join_Control Logical_Order_Exception Lowercase Math " +
  "Modifier_Combining_Mark Noncharacter_Code_Point Other_Alphabetic Other_Default_Ignorable_Code_Point " +
  "Other_Grapheme_Extend Other_ID_Continue Other_ID_Start Other_Lowercase Other_Math Other_Uppercase " +
  "Pattern_Syntax Pattern_White_Space Prepended_Concatenation_Mark Quotation_Mark Radical Regional_Indicator " +
  "Sentence_Terminal Soft_Dotted Terminal_Punctuation Unified_Ideograph Uppercase Variation_Selector White_Space " +
  "XID_Continue XID_Start";
const CLASSES_GC_SRC =
  "Cased_Letter Close_Punctuation Connector_Punctuation Control Currency_Symbol Dash_Punctuation Decimal_Number " +
  "Enclosing_Mark Final_Punctuation Format Initial_Punctuation Letter Letter_Number Line_Separator " +
  "Lowercase_Letter Mark Math_Symbol Modifier_Letter Modifier_Symbol Nonspacing_Mark Number Open_Punctuation " +
  "Other Other_Letter Other_Number Other_Punctuation Other_Symbol Paragraph_Separator Private_Use Punctuation " +
  "Separator Space_Separator Spacing_Mark Symbol Titlecase_Letter Unassigned Uppercase_Letter";
const CLASSES_SC_SRC =
  "Adlam Ahom Anatolian_Hieroglyphs Arabic Armenian Avestan Balinese Bamum Bassa_Vah Batak Bengali Bhaiksuki " +
  "Bopomofo Brahmi Braille Buginese Buhid Canadian_Aboriginal Carian Caucasian_Albanian Chakma Cham Cherokee " +
  "Chorasmian Common Coptic Cuneiform Cypriot Cypro_Minoan Cyrillic Deseret Devanagari Dives_Akuru Dogra Duployan " +
  "Egyptian_Hieroglyphs Elbasan Elymaic Ethiopic Garay Georgian Glagolitic Gothic Grantha Greek Gujarati " +
  "Gunjala_Gondi Gurmukhi Gurung_Khema Han Hangul Hanifi_Rohingya Hanunoo Hatran Hebrew Hiragana Imperial_Aramaic " +
  "Inherited Inscriptional_Pahlavi Inscriptional_Parthian Javanese Kaithi Kannada Katakana Kawi Kayah_Li " +
  "Kharoshthi Khitan_Small_Script Khmer Khojki Khudawadi Kirat_Rai Lao Latin Lepcha Limbu Linear_A Linear_B Lisu " +
  "Lycian Lydian Mahajani Makasar Malayalam Mandaic Manichaean Marchen Masaram_Gondi Medefaidrin Meetei_Mayek " +
  "Mende_Kikakui Meroitic_Cursive Meroitic_Hieroglyphs Miao Modi Mongolian Mro Multani Myanmar Nabataean " +
  "Nag_Mundari Nandinagari New_Tai_Lue Newa Nko Nushu Nyiakeng_Puachue_Hmong Ogham Ol_Chiki Ol_Onal Old_Hungarian " +
  "Old_Italic Old_North_Arabian Old_Permic Old_Persian Old_Sogdian Old_South_Arabian Old_Turkic Old_Uyghur Oriya " +
  "Osage Osmanya Pahawh_Hmong Palmyrene Pau_Cin_Hau Phags_Pa Phoenician Psalter_Pahlavi Rejang Runic Samaritan " +
  "Saurashtra Sharada Shavian Siddham SignWriting Sinhala Sogdian Sora_Sompeng Soyombo Sundanese Sunuwar " +
  "Syloti_Nagri Syriac Tagalog Tagbanwa Tai_Le Tai_Tham Tai_Viet Takri Tamil Tangsa Tangut Telugu Thaana Thai " +
  "Tibetan Tifinagh Tirhuta Todhri Toto Tulu_Tigalari Ugaritic Vai Vithkuqi Wancho Warang_Citi Yezidi Yi " +
  "Zanabazar_Square";
const CLASSES_SCX_SRC =
  "Adlam Ahom Anatolian_Hieroglyphs Arabic Armenian Avestan Balinese Bamum Bassa_Vah Batak Bengali Bhaiksuki " +
  "Bopomofo Brahmi Braille Buginese Buhid Canadian_Aboriginal Carian Caucasian_Albanian Chakma Cham Cherokee " +
  "Chorasmian Common Coptic Cuneiform Cypriot Cypro_Minoan Cyrillic Deseret Devanagari Dives_Akuru Dogra Duployan " +
  "Egyptian_Hieroglyphs Elbasan Elymaic Ethiopic Garay Georgian Glagolitic Gothic Grantha Greek Gujarati " +
  "Gunjala_Gondi Gurmukhi Gurung_Khema Han Hangul Hanifi_Rohingya Hanunoo Hatran Hebrew Hiragana Imperial_Aramaic " +
  "Inherited Inscriptional_Pahlavi Inscriptional_Parthian Javanese Kaithi Kannada Katakana Kawi Kayah_Li " +
  "Kharoshthi Khitan_Small_Script Khmer Khojki Khudawadi Kirat_Rai Lao Latin Lepcha Limbu Linear_A Linear_B Lisu " +
  "Lycian Lydian Mahajani Makasar Malayalam Mandaic Manichaean Marchen Masaram_Gondi Medefaidrin Meetei_Mayek " +
  "Mende_Kikakui Meroitic_Cursive Meroitic_Hieroglyphs Miao Modi Mongolian Mro Multani Myanmar Nabataean " +
  "Nag_Mundari Nandinagari New_Tai_Lue Newa Nko Nushu Nyiakeng_Puachue_Hmong Ogham Ol_Chiki Ol_Onal Old_Hungarian " +
  "Old_Italic Old_North_Arabian Old_Permic Old_Persian Old_Sogdian Old_South_Arabian Old_Turkic Old_Uyghur Oriya " +
  "Osage Osmanya Pahawh_Hmong Palmyrene Pau_Cin_Hau Phags_Pa Phoenician Psalter_Pahlavi Rejang Runic Samaritan " +
  "Saurashtra Sharada Shavian Siddham SignWriting Sinhala Sogdian Sora_Sompeng Soyombo Sundanese Sunuwar " +
  "Syloti_Nagri Syriac Tagalog Tagbanwa Tai_Le Tai_Tham Tai_Viet Takri Tamil Tangsa Tangut Telugu Thaana Thai " +
  "Tibetan Tifinagh Tirhuta Todhri Toto Tulu_Tigalari Ugaritic Vai Vithkuqi Wancho Warang_Citi Yezidi Yi " +
  "Zanabazar_Square";
const CLASSES_AGE_SRC =
  "V10_0 V11_0 V12_0 V12_1 V13_0 V14_0 V15_0 V15_1 V16_0 V1_1 V2_0 V2_1 V3_0 V3_1 V3_2 V4_0 V4_1 V5_0 V5_1 V5_2 " +
  "V6_0 V6_1 V6_2 V6_3 V7_0 V8_0 V9_0";
const CLASSES_GCB_SRC =
  "CR Control Extend L LF LV LVT Prepend Regional_Indicator SpacingMark T V ZWJ";
const CLASSES_SB_SRC =
  "ATerm CR Close Extend Format LF Lower Numeric OLetter SContinue STerm Sep Sp Upper";
const CLASSES_WB_SRC =
  "ALetter CR Double_Quote Extend ExtendNumLet Format Hebrew_Letter Katakana LF MidLetter MidNum MidNumLet " +
  "Newline Numeric Regional_Indicator Single_Quote WSegSpace ZWJ";
/** key -> [cost of \p, cost of \P] in bytes of compiled regex, measured against bathys-proto (wasm). */
const COSTS_SRC =
  "age:V10_0=24669,21617 age:V11_0=25264,22073 age:V12_0=25888,22547 age:V12_1=25264,22547 age:V13_0=25888,22547 " +
  "age:V14_0=26543,23043 age:V15_0=27232,23561 age:V15_1=27232,23561 age:V16_0=27959,24102 age:V1_1=9237,8848 " +
  "age:V2_0=10537,10865 age:V2_1=10537,10865 age:V3_0=12708,12408 age:V3_1=14265,13705 age:V3_2=14073,13356 " +
  "age:V4_0=14664,13887 age:V4_1=15533,14461 age:V5_0=16007,14872 age:V5_1=16775,15306 age:V5_2=17922,16255 " +
  "age:V6_0=19238,17330 age:V6_1=19970,18234 age:V6_2=19970,18234 age:V6_3=19970,18234 age:V7_0=22547,20358 " +
  "age:V8_0=23043,20761 age:V9_0=24102,21181 b:ASCII_Hex_Digit=56,560 b:Alphabetic=25264,24102 " +
  "b:Bidi_Control=176,828 b:Bidi_Mirrored=3017,4509 b:Case_Ignorable=13188,18891 b:Cased=5592,6657 " +
  "b:Changes_When_Casefolded=13887,15766 b:Changes_When_Casemapped=4529,5622 " +
  "b:Changes_When_Lowercased=13528,15306 b:Changes_When_Titlecased=13887,15766 " +
  "b:Changes_When_Uppercased=14073,15766 b:Dash=864,2138 b:Default_Ignorable_Code_Point=772,2219 " +
  "b:Deprecated=384,1406 b:Diacritic=7157,12708 b:Emoji=4152,5562 b:Emoji_Component=476,1507 " +
  "b:Emoji_Modifier=112,676 b:Emoji_Modifier_Base=1153,2391 b:Emoji_Presentation=2605,3672 " +
  "b:Extended_Pictographic=2727,3751 b:Extender=1573,4169 b:Grapheme_Base=30390,27232 " +
  "b:Grapheme_Extend=10865,16007 b:Grapheme_Link=2187,5390 b:Hex_Digit=200,780 b:Hyphen=440,1449 " +
  "b:IDS_Binary_Operator=156,825 b:IDS_Trinary_Operator=88,660 b:IDS_Unary_Operator=88,640 " +
  "b:ID_Compat_Math_Continue=584,1482 b:ID_Compat_Math_Start=436,1259 b:ID_Continue=26543,24669 " +
  "b:ID_Start=23043,23043 b:Ideographic=2082,2078 b:Join_Control=88,660 b:Logical_Order_Exception=284,1045 " +
  "b:Lowercase=15533,17621 b:Math=3890,5053 b:Modifier_Combining_Mark=276,896 b:Noncharacter_Code_Point=1032,2800 " +
  "b:Other_Alphabetic=7854,11335 b:Other_Default_Ignorable_Code_Point=544,1580 b:Other_Grapheme_Extend=1788,4040 " +
  "b:Other_ID_Continue=352,1279 b:Other_ID_Start=208,953 b:Other_Lowercase=1049,2476 b:Other_Math=3660,4733 " +
  "b:Other_Uppercase=336,1073 b:Pattern_Syntax=961,1726 b:Pattern_White_Space=180,776 " +
  "b:Prepended_Concatenation_Mark=332,1121 b:Quotation_Mark=452,1328 b:Radical=212,712 " +
  "b:Regional_Indicator=112,676 b:Sentence_Terminal=3088,7013 b:Soft_Dotted=1195,2800 " +
  "b:Terminal_Punctuation=3905,8421 b:Unified_Ideograph=1467,1480 b:Uppercase=14872,16775 " +
  "b:Variation_Selector=264,1032 b:White_Space=360,1012 b:XID_Continue=27232,24669 b:XID_Start=23561,23561 " +
  "gc:ASCII=40,480 gc:Any=500,32 gc:Assigned=27232,23043 gc:Cased_Letter=5178,6078 gc:Close_Punctuation=1905,3221 " +
  "gc:Connector_Punctuation=284,988 gc:Control=107,536 gc:Currency_Symbol=906,2499 gc:Dash_Punctuation=735,1915 " +
  "gc:Decimal_Number=2706,6786 gc:Enclosing_Mark=245,1095 gc:Final_Punctuation=296,948 gc:Format=936,2523 " +
  "gc:Initial_Punctuation=316,968 gc:Letter=23043,23043 gc:Letter_Number=584,1676 gc:Line_Separator=48,660 " +
  "gc:Lowercase_Letter=15086,17048 gc:Mark=10130,14664 gc:Math_Symbol=2120,3725 gc:Modifier_Letter=2651,5714 " +
  "gc:Modifier_Symbol=1077,2391 gc:Nonspacing_Mark=10432,15533 gc:Number=5178,10865 gc:Open_Punctuation=1980,3261 " +
  "gc:Other=23043,27232 gc:Other_Letter=18234,19970 gc:Other_Number=2706,5874 gc:Other_Punctuation=6008,11585 " +
  "gc:Other_Symbol=7013,9077 gc:Paragraph_Separator=48,660 gc:Private_Use=448,620 gc:Punctuation=6374,12263 " +
  "gc:Separator=320,971 gc:Space_Separator=300,953 gc:Spacing_Mark=5562,8559 gc:Symbol=8489,11458 " +
  "gc:Titlecase_Letter=296,896 gc:Unassigned=23043,27232 gc:Uppercase_Letter=14664,16511 gcb:CR=16,520 " +
  "gcb:Control=821,2066 gcb:Extend=10979,16255 gcb:L=176,819 gcb:LF=16,520 gcb:LV=10865,14461 gcb:LVT=13887,11458 " +
  "gcb:Prepend=656,1894 gcb:Regional_Indicator=112,676 gcb:SpacingMark=4733,7570 gcb:T=176,680 gcb:V=296,948 " +
  "gcb:ZWJ=48,660 sb:ATerm=192,917 sb:CR=16,520 sb:Close=1386,2770 sb:Extend=10229,14872 sb:Format=669,2086 " +
  "sb:LF=16,520 sb:Lower=15533,17621 sb:Numeric=2908,7060 sb:OLetter=19238,20761 sb:SContinue=672,1723 " +
  "sb:STerm=3000,6966 sb:Sep=120,716 sb:Sp=340,991 sb:Upper=14872,16775 sc:Adlam=176,717 sc:Ahom=176,732 " +
  "sc:Anatolian_Hieroglyphs=144,676 sc:Arabic=1936,2560 sc:Armenian=232,807 sc:Avestan=121,624 " +
  "sc:Balinese=139,624 sc:Bamum=232,890 sc:Bassa_Vah=120,717 sc:Batak=104,624 sc:Bengali=380,848 " +
  "sc:Bhaiksuki=196,752 sc:Bopomofo=155,860 sc:Brahmi=177,660 sc:Braille=88,640 sc:Buginese=104,644 " +
  "sc:Buhid=88,624 sc:Canadian_Aboriginal=224,872 sc:Carian=144,660 sc:Caucasian_Albanian=156,680 " +
  "sc:Chakma=156,712 sc:Cham=160,752 sc:Cherokee=228,856 sc:Chorasmian=144,624 sc:Common=6786,8354 " +
  "sc:Coptic=176,768 sc:Cuneiform=301,768 sc:Cypriot=201,704 sc:Cypro_Minoan=144,676 sc:Cyrillic=652,1557 " +
  "sc:Deseret=144,624 sc:Devanagari=280,943 sc:Dives_Akuru=276,832 sc:Dogra=112,676 sc:Duployan=232,772 " +
  "sc:Egyptian_Hieroglyphs=280,692 sc:Elbasan=112,624 sc:Elymaic=112,608 sc:Ethiopic=1089,1877 sc:Garay=176,680 " +
  "sc:Georgian=348,977 sc:Glagolitic=268,897 sc:Gothic=144,660 sc:Grantha=419,977 sc:Greek=1206,2107 " +
  "sc:Gujarati=380,848 sc:Gunjala_Gondi=237,812 sc:Gurmukhi=420,909 sc:Gurung_Khema=112,676 sc:Han=1911,1905 " +
  "sc:Hangul=768,1408 sc:Hanifi_Rohingya=120,644 sc:Hanunoo=88,644 sc:Hatran=140,664 sc:Hebrew=313,909 " +
  "sc:Hiragana=389,1160 sc:Imperial_Aramaic=120,644 sc:Inherited=1272,2861 sc:Inscriptional_Pahlavi=120,644 " +
  "sc:Inscriptional_Parthian=120,644 sc:Javanese=160,716 sc:Kaithi=157,696 sc:Kannada=361,828 " +
  "sc:Katakana=644,1550 sc:Kawi=176,732 sc:Kayah_Li=104,696 sc:Kharoshthi=277,780 sc:Khitan_Small_Script=208,836 " +
  "sc:Khmer=196,735 sc:Khojki=156,712 sc:Khudawadi=156,732 sc:Kirat_Rai=112,677 sc:Lao=300,807 sc:Latin=1521,2605 " +
  "sc:Lepcha=160,680 sc:Limbu=180,720 sc:Linear_A=193,680 sc:Linear_B=309,741 sc:Lisu=168,872 sc:Lycian=112,624 " +
  "sc:Lydian=120,644 sc:Mahajani=112,696 sc:Makasar=112,696 sc:Malayalam=240,688 sc:Mandaic=104,592 " +
  "sc:Manichaean=120,644 sc:Marchen=176,752 sc:Masaram_Gondi=256,812 sc:Medefaidrin=144,676 " +
  "sc:Meetei_Mayek=139,787 sc:Mende_Kikakui=156,696 sc:Meroitic_Cursive=176,680 sc:Meroitic_Hieroglyphs=112,624 " +
  "sc:Miao=212,732 sc:Modi=156,696 sc:Mongolian=284,932 sc:Mro=140,716 sc:Multani=180,756 sc:Myanmar=288,1052 " +
  "sc:Nabataean=120,645 sc:Nag_Mundari=112,696 sc:Nandinagari=176,753 sc:New_Tai_Lue=180,700 sc:Newa=156,696 " +
  "sc:Nko=88,536 sc:Nushu=232,872 sc:Nyiakeng_Puachue_Hmong=176,752 sc:Ogham=88,624 sc:Ol_Chiki=88,624 " +
  "sc:Ol_Onal=120,696 sc:Old_Hungarian=157,660 sc:Old_Italic=120,644 sc:Old_North_Arabian=112,624 " +
  "sc:Old_Permic=112,644 sc:Old_Persian=156,680 sc:Old_Sogdian=112,624 sc:Old_South_Arabian=112,624 " +
  "sc:Old_Turkic=144,624 sc:Old_Uyghur=144,660 sc:Oriya=380,868 sc:Osage=156,680 sc:Osmanya=120,644 " +
  "sc:Pahawh_Hmong=252,772 sc:Palmyrene=112,624 sc:Pau_Cin_Hau=112,676 sc:Phags_Pa=88,676 sc:Phoenician=120,644 " +
  "sc:Psalter_Pahlavi=140,664 sc:Rejang=139,735 sc:Runic=139,680 sc:Samaritan=104,556 sc:Saurashtra=139,696 " +
  "sc:Sharada=144,676 sc:Shavian=112,624 sc:Siddham=156,712 sc:SignWriting=176,716 sc:Sinhala=388,1024 " +
  "sc:Sogdian=144,660 sc:Sora_Sompeng=120,716 sc:Soyombo=144,712 sc:Sundanese=120,660 sc:Sunuwar=120,696 " +
  "sc:Syloti_Nagri=88,676 sc:Syriac=196,720 sc:Tagalog=104,644 sc:Tagbanwa=124,684 sc:Tai_Le=104,664 " +
  "sc:Tai_Tham=236,757 sc:Tai_Viet=139,696 sc:Takri=144,712 sc:Tamil=509,1049 sc:Tangsa=176,748 sc:Tangut=312,821 " +
  "sc:Telugu=360,807 sc:Thaana=68,571 sc:Thai=120,628 sc:Tibetan=313,688 sc:Tifinagh=160,732 sc:Tirhuta=156,696 " +
  "sc:Todhri=112,624 sc:Toto=112,696 sc:Tulu_Tigalari=336,893 sc:Ugaritic=120,644 sc:Vai=120,676 " +
  "sc:Vithkuqi=277,799 sc:Wancho=120,676 sc:Warang_Citi=156,712 sc:Yezidi=139,664 sc:Yi=176,675 " +
  "sc:Zanabazar_Square=144,676 scx:Adlam=336,1132 scx:Ahom=176,732 scx:Anatolian_Hieroglyphs=144,676 " +
  "scx:Arabic=1851,2770 scx:Armenian=268,900 scx:Avestan=208,876 scx:Balinese=139,624 scx:Bamum=232,890 " +
  "scx:Bassa_Vah=120,717 scx:Batak=104,624 scx:Bengali=735,1518 scx:Bhaiksuki=196,752 scx:Bopomofo=476,1370 " +
  "scx:Brahmi=177,660 scx:Braille=88,640 scx:Buginese=156,840 scx:Buhid=120,680 scx:Canadian_Aboriginal=224,872 " +
  "scx:Carian=280,1023 scx:Caucasian_Albanian=248,848 scx:Chakma=264,927 scx:Cham=160,752 scx:Cherokee=344,1008 " +
  "scx:Chorasmian=144,624 scx:Common=6043,7013 scx:Coptic=428,1228 scx:Cuneiform=301,768 scx:Cypriot=276,796 " +
  "scx:Cypro_Minoan=200,799 scx:Cyrillic=804,1969 scx:Deseret=144,624 scx:Devanagari=456,1416 " +
  "scx:Dives_Akuru=276,832 scx:Dogra=224,965 scx:Duployan=396,1157 scx:Egyptian_Hieroglyphs=280,692 " +
  "scx:Elbasan=176,772 scx:Elymaic=112,608 scx:Ethiopic=1126,1969 scx:Garay=252,812 scx:Georgian=472,1289 " +
  "scx:Glagolitic=629,1743 scx:Gothic=248,848 scx:Grantha=744,1602 scx:Greek=1451,2424 scx:Gujarati=488,1157 " +
  "scx:Gunjala_Gondi=324,960 scx:Gurmukhi=528,1216 scx:Gurung_Khema=168,768 scx:Han=2618,3163 scx:Hangul=956,1692 " +
  "scx:Hanifi_Rohingya=268,903 scx:Hanunoo=88,644 scx:Hatran=140,664 scx:Hebrew=348,1001 scx:Hiragana=705,1650 " +
  "scx:Imperial_Aramaic=120,644 scx:Inherited=1109,2338 scx:Inscriptional_Pahlavi=120,644 " +
  "scx:Inscriptional_Parthian=120,644 scx:Javanese=160,716 scx:Kaithi=320,1179 scx:Kannada=600,1361 " +
  "scx:Katakana=853,1874 scx:Kawi=176,732 scx:Kayah_Li=88,676 scx:Kharoshthi=277,780 " +
  "scx:Khitan_Small_Script=208,836 scx:Khmer=196,735 scx:Khojki=264,1001 scx:Khudawadi=264,1019 " +
  "scx:Kirat_Rai=112,677 scx:Lao=300,807 scx:Latin=2219,3512 scx:Lepcha=160,680 scx:Limbu=232,812 " +
  "scx:Linear_A=229,772 scx:Linear_B=384,797 scx:Lisu=288,1181 scx:Lycian=168,821 scx:Lydian=208,897 " +
  "scx:Mahajani=256,1041 scx:Makasar=112,696 scx:Malayalam=420,1160 scx:Mandaic=139,663 scx:Manichaean=155,716 " +
  "scx:Marchen=176,752 scx:Masaram_Gondi=309,907 scx:Medefaidrin=144,676 scx:Meetei_Mayek=139,787 " +
  "scx:Mende_Kikakui=156,696 scx:Meroitic_Cursive=176,680 scx:Meroitic_Hieroglyphs=168,819 scx:Miao=212,732 " +
  "scx:Modi=208,893 scx:Mongolian=368,1128 scx:Mro=140,716 scx:Multani=232,848 scx:Myanmar=320,1144 " +
  "scx:Nabataean=120,645 scx:Nag_Mundari=112,696 scx:Nandinagari=408,1318 scx:New_Tai_Lue=180,700 " +
  "scx:Newa=156,696 scx:Nko=215,792 scx:Nushu=232,872 scx:Nyiakeng_Puachue_Hmong=176,752 scx:Ogham=88,624 " +
  "scx:Ol_Chiki=88,624 scx:Ol_Onal=176,787 scx:Old_Hungarian=301,1023 scx:Old_Italic=120,644 " +
  "scx:Old_North_Arabian=112,624 scx:Old_Permic=248,906 scx:Old_Persian=156,680 scx:Old_Sogdian=112,624 " +
  "scx:Old_South_Arabian=112,624 scx:Old_Turkic=232,913 scx:Old_Uyghur=208,824 scx:Oriya=508,1144 " +
  "scx:Osage=268,868 scx:Osmanya=120,644 scx:Pahawh_Hmong=252,772 scx:Palmyrene=112,624 scx:Pau_Cin_Hau=112,676 " +
  "scx:Phags_Pa=264,1055 scx:Phoenician=120,644 scx:Psalter_Pahlavi=177,735 scx:Rejang=139,735 scx:Runic=120,660 " +
  "scx:Samaritan=155,752 scx:Saurashtra=139,696 scx:Sharada=372,1187 scx:Shavian=144,680 scx:Siddham=156,712 " +
  "scx:SignWriting=176,716 scx:Sinhala=476,1262 scx:Sogdian=176,732 scx:Sora_Sompeng=120,716 scx:Soyombo=144,712 " +
  "scx:Sundanese=120,660 scx:Sunuwar=256,868 scx:Syloti_Nagri=176,860 scx:Syriac=576,1303 scx:Tagalog=124,664 " +
  "scx:Tagbanwa=160,740 scx:Tai_Le=215,848 scx:Tai_Tham=236,757 scx:Tai_Viet=139,696 scx:Takri=256,1001 " +
  "scx:Tamil=744,1632 scx:Tangsa=176,748 scx:Tangut=416,1107 scx:Telugu=489,1085 scx:Thaana=252,923 " +
  "scx:Thai=248,851 scx:Tibetan=364,848 scx:Tifinagh=256,884 scx:Tirhuta=333,1148 scx:Todhri=252,851 " +
  "scx:Toto=144,787 scx:Tulu_Tigalari=549,1435 scx:Ugaritic=120,644 scx:Vai=120,676 scx:Vithkuqi=277,799 " +
  "scx:Wancho=120,676 scx:Warang_Citi=156,712 scx:Yezidi=252,851 scx:Yi=356,1112 scx:Zanabazar_Square=144,676 " +
  "wb:ALetter=19597,20761 wb:CR=16,520 wb:Double_Quote=16,520 wb:Extend=10330,14872 wb:ExtendNumLet=304,1008 " +
  "wb:Format=616,1973 wb:Hebrew_Letter=296,913 wb:Katakana=680,1607 wb:LF=16,520 wb:MidLetter=372,1305 " +
  "wb:MidNum=431,1401 wb:MidNumLet=232,955 wb:Newline=139,735 wb:Numeric=2908,7060 wb:Regional_Indicator=112,676 " +
  "wb:Single_Quote=16,520 wb:WSegSpace=264,896 wb:ZWJ=48,660";

const pairMap = (src: string): Map<string, string> => new Map(src.split(" ").filter(Boolean).map((p) => { const i = p.indexOf("="); return i === -1 ? [p, p] : [p.slice(0, i), p.slice(i + 1)]; }));
const setOf = (src: string): Set<string> => new Set(src.split(" ").filter(Boolean));

export const PROPERTY_NAMES = pairMap(PROPERTY_NAMES_SRC);
export const PROPERTY_VALUES: ReadonlyMap<string, ReadonlyMap<string, string>> = new Map([
  ["Age", pairMap(VALUES_AGE_SRC)],
  ["General_Category", pairMap(VALUES_GENERAL_CATEGORY_SRC)],
  ["Grapheme_Cluster_Break", pairMap(VALUES_GRAPHEME_CLUSTER_BREAK_SRC)],
  ["Script", pairMap(VALUES_SCRIPT_SRC)],
  ["Script_Extensions", pairMap(VALUES_SCRIPT_EXTENSIONS_SRC)],
  ["Sentence_Break", pairMap(VALUES_SENTENCE_BREAK_SRC)],
  ["Word_Break", pairMap(VALUES_WORD_BREAK_SRC)],
]);
export const CLASS_NAMES: Readonly<Record<string, ReadonlySet<string>>> = {
  bool: setOf(CLASSES_BOOL_SRC),
  gc: setOf(CLASSES_GC_SRC),
  sc: setOf(CLASSES_SC_SRC),
  scx: setOf(CLASSES_SCX_SRC),
  age: setOf(CLASSES_AGE_SRC),
  gcb: setOf(CLASSES_GCB_SRC),
  sb: setOf(CLASSES_SB_SRC),
  wb: setOf(CLASSES_WB_SRC),
};
const COSTS = new Map(COSTS_SRC.split(" ").filter(Boolean).map((e) => { const [k, v] = e.split("="); const [a, b] = v!.split(","); return [k!, [Number(a), Number(b)] as const]; }));

/** UAX44-LM3 as regex-syntax applies it (symbolic_name_normalize): drop an "is" prefix, spaces, "_" and "-", lowercase, keep ASCII only. */
export function normalizeName(x: string): string {
  let s = x;
  const is = s.length >= 2 && s.slice(0, 2).toLowerCase() === "is";
  if (is) s = s.slice(2);
  let out = "";
  for (const c of s) {
    if (c === " " || c === "_" || c === "-") continue;
    const cp = c.codePointAt(0)!;
    if (cp > 0x7f) continue;
    out += c >= "A" && c <= "Z" ? c.toLowerCase() : c;
  }
  return is && out === "c" ? "isc" : out;
}

/** A canonical class (`b:Alphabetic`, `gc:Letter`, `sc:Greek`, `age:V1_1`, `scx:Greek`, ...), or why regex-syntax refuses the name. */
export type UnicodeClass = { key: string; negated: boolean } | { error: string };

function gencat(norm: string): string | null {
  if (norm === "any") return "Any";
  if (norm === "assigned") return "Assigned";
  if (norm === "ascii") return "ASCII";
  return PROPERTY_VALUES.get("General_Category")!.get(norm) ?? null;
}

const GC_OK = (c: string) => c === "Any" || c === "Assigned" || c === "ASCII" || c === "Decimal_Number" || CLASS_NAMES.gc!.has(c);

function binary(name: string): string | { error: string } {
  const norm = normalizeName(name);
  if (norm !== "cf" && norm !== "sc" && norm !== "lc") {
    const canon = PROPERTY_NAMES.get(norm);
    if (canon !== undefined) return canon === "Decimal_Number" || canon === "White_Space" || CLASS_NAMES.bool!.has(canon) ? `b:${canon}` : { error: "Unicode property not found" };
  }
  const g = gencat(norm);
  if (g !== null) return GC_OK(g) ? `gc:${g}` : { error: "Unicode property value not found" };
  const sc = PROPERTY_VALUES.get("Script")!.get(norm);
  if (sc !== undefined) return CLASS_NAMES.sc!.has(sc) ? `sc:${sc}` : { error: "Unicode property value not found" };
  return { error: "Unicode property not found" };
}

const BY_VALUE: Record<string, [string, string]> = {
  Age: ["age", "Age"], Script_Extensions: ["scx", "Script_Extensions"], Grapheme_Cluster_Break: ["gcb", "Grapheme_Cluster_Break"],
  Sentence_Break: ["sb", "Sentence_Break"], Word_Break: ["wb", "Word_Break"],
};

/**
 * The class a \\p escape names: `body` is the text between the braces (or the one letter), `upper`
 * is \\P. `name!=value` negates like \\P; `name:value` and `name=value` select by value.
 */
export function unicodeClass(body: string, upper: boolean, oneLetter: boolean): UnicodeClass {
  let negated = upper;
  if (oneLetter) { const r = binary(body); return typeof r === "string" ? { key: r, negated } : r; }
  let name: string | null = null, value = "";
  const ne = body.indexOf("!=");
  if (ne !== -1) { name = body.slice(0, ne); value = body.slice(ne + 2); negated = !negated; }
  else if (body.indexOf(":") !== -1) { const i = body.indexOf(":"); name = body.slice(0, i); value = body.slice(i + 1); }
  else if (body.indexOf("=") !== -1) { const i = body.indexOf("="); name = body.slice(0, i); value = body.slice(i + 1); }
  if (name === null) { const r = binary(body); return typeof r === "string" ? { key: r, negated } : r; }
  const prop = PROPERTY_NAMES.get(normalizeName(name));
  if (prop === undefined) return { error: "Unicode property not found" };
  const v = normalizeName(value);
  if (prop === "General_Category") { const g = gencat(v); return g === null || !GC_OK(g) ? { error: "Unicode property value not found" } : { key: `gc:${g}`, negated }; }
  if (prop === "Script") { const sc = PROPERTY_VALUES.get("Script")!.get(v); return sc === undefined || !CLASS_NAMES.sc!.has(sc) ? { error: "Unicode property value not found" } : { key: `sc:${sc}`, negated }; }
  const vals = PROPERTY_VALUES.get(prop);
  if (!vals) return { error: "Unicode property value not found" };
  const canon = vals.get(v);
  if (canon === undefined) return { error: "Unicode property value not found" };
  const bv = BY_VALUE[prop];
  if (!bv || !CLASS_NAMES[bv[0]]!.has(canon)) return { error: "Unicode property not found" };
  return { key: `${bv[0]}:${canon}`, negated };
}

/** Measured compiled cost of one class (bytes), or undefined when not measured. */
export function unicodeClassCost(key: string, negated: boolean): number | undefined {
  const c = COSTS.get(key);
  return c === undefined ? undefined : c[negated ? 1 : 0];
}

/** Every canonical class key (for tests and the cost generator). */
export function allClassKeys(): string[] {
  const out: string[] = [];
  for (const c of CLASS_NAMES.bool!) out.push(`b:${c}`);
  out.push("b:Decimal_Number");
  for (const c of [...CLASS_NAMES.gc!, "Any", "Assigned", "ASCII", "Decimal_Number"]) out.push(`gc:${c}`);
  for (const k of ["sc", "scx", "age", "gcb", "sb", "wb"]) for (const c of CLASS_NAMES[k]!) out.push(`${k}:${c}`);
  return [...new Set(out)];
}
