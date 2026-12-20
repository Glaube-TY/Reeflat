import {View,mount} from "nsh";
import {CategoryChart} from "./CategoryChart";
import {appearanceTokens} from "./native-appearance";

mount(()=><View class="flex-1" style={{backgroundColor:appearanceTokens().surface}}>
 <CategoryChart testID="category-chart" currency="CNY" label="分类" categories={new Map([["small",125n],["very long category name over one hundred pixels",430n],["large",1338n]])}/>
 <CategoryChart testID="trend-chart" currency="CNY" label="日趋势" month="2024-02" income="收入" expense="支出"
  days={new Map([["2024-02-01",{income:3520n,expense:0n}],["2024-02-02",{income:9000n,expense:1000n}],["2024-02-03",{income:10036n,expense:12001n}],["2024-02-04",{income:104525n,expense:6500n}]])}/>
</View>);
